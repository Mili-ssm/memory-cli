//! Mirrors `memory_cli/commands/diagnostics.py` (`cmd_diagnostics`).
//!
//! `mem [--root R] diagnostics [--host claude|codex]`, native: the JSON report of the host, the plugin manifest, the
//! Codex roles, the store, the last observed hook and the programs found on `PATH`. It only reads: no lock, no
//! folder, no write, so any answer can still be left to Python before the first byte is printed.
//!
//! Handed to `mem-py` (before anything is printed) for: Windows (`os.access` there is another question), a sandboxed
//! or clock-pinned session, a `MEM_REQUIRE_PROTOCOL` Python refuses, an environment that is not text, a `~user` store
//! path, a path Python would raise on or print another way (a NUL, a file whose `stat` fails for a reason other than a
//! missing path, which Python 3.12's `Path.is_file` raises), a manifest or log line only Python's JSON reader reads, a
//! log time that is not `YYYY-MM-DDTHH:MM:SS` with `Z` or `+HH:MM` (`datetime.fromisoformat` takes more forms), the
//! VS Code extensions of Codex (`find_codex` picks the newest), a missing `HOME` where Python asks the account, and
//! every option shape but `--host claude|codex` and `-h` (abbreviations, `=`, repeats). `--help` comes from clap.

use crate::cli;
use clap::{Arg, Command};
use mem_core::config::{self, Env, StoreSource};
use mem_core::platform::{WINDOWS, executables, files as platform_files};
use mem_core::py::{self, dates, json};
use mem_core::usage::Json;
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// `ROLES`: the Codex agents the memory plugin installs.
const ROLES: [&str; 5] = [
    "memory-curator",
    "memory-recorder",
    "memory-researcher",
    "memory-status-checker",
    "memory-synthesizer",
];
/// The hook events the manifest lists, in the report's order.
const MANIFEST_EVENTS: [&str; 5] = [
    "SessionStart",
    "SessionEnd",
    "SubagentStart",
    "PreCompact",
    "PostCompact",
];
/// The hooks the log stamps count (`_hook_stamp`).
const LOGGED_HOOKS: [&str; 5] = [
    "session-index",
    "session-start",
    "session-end",
    "post-compact",
    "signal",
];
/// `_last_hook` reads the end of the log: this many lines.
const LOG_TAIL: usize = 1000;
const HINT: &str = "host, trust and manifest are known only inside a plugin hook; pass --host claude or --host codex to read a manifest";

/// The answer is Python's: this port cannot say what Python would print.
#[derive(Debug, PartialEq, Eq)]
struct OnlyPython;

type Facts<T> = Result<T, OnlyPython>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    Claude,
    Codex,
    Unknown,
}

impl Host {
    fn name(self) -> &'static str {
        match self {
            Host::Claude => "claude",
            Host::Codex => "codex",
            Host::Unknown => "unknown",
        }
    }

    fn named(text: &str) -> Self {
        match text {
            "claude" => Host::Claude,
            "codex" => Host::Codex,
            _ => Host::Unknown,
        }
    }
}

fn command() -> Command {
    Command::new("diagnostics")
        .bin_name("mem diagnostics")
        .about("report local host configuration and observed hook delivery")
        .disable_version_flag(true)
        .arg(
            Arg::new("host")
                .long("host")
                .value_name("HOST")
                .value_parser(["claude", "codex"])
                .help("host to inspect (otherwise detected where possible)"),
        )
}

/// What the words after `diagnostics` ask for.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Help,
    Report { host: Option<Host> },
}

/// `None` for every shape argparse words itself or reads by its abbreviation rules.
fn parse(words: &[&str]) -> Option<Asked> {
    match words {
        [] => Some(Asked::Report { host: None }),
        ["-h" | "--help"] => Some(Asked::Help),
        ["--host", name @ ("claude" | "codex")] => Some(Asked::Report {
            host: Some(Host::named(name)),
        }),
        _ => None,
    }
}

/// What `mem diagnostics WORDS...` asks, `None` when Python must answer it.
fn plan(rest: &[OsString], env: &Env) -> Option<Asked> {
    if cli::defers_for_sandbox_clock_or_refused_protocol(env) {
        return None;
    }
    // help is the native text everywhere; only the report itself defers on Windows
    parse(&cli::plain_words(rest)?).filter(|asked| *asked == Asked::Help || !WINDOWS)
}

/// `args.host or MEM_HOST or ("codex" if CODEX_THREAD_ID else "unknown")`, anything but the two hosts being unknown.
fn host_of(flag: Option<Host>, env: &Env) -> Host {
    flag.unwrap_or_else(|| {
        env.get("MEM_HOST").map_or_else(
            || {
                if env.get("CODEX_THREAD_ID").is_some() {
                    Host::Codex
                } else {
                    Host::Unknown
                }
            },
            Host::named,
        )
    })
}

/// `str(Path(path))` on POSIX: empty and `.` components dropped, the slashes of the root folded (`//` kept), `.` for
/// nothing. `None` for a path that is not text or holds a NUL (Python raises on it).
fn path_text(path: &Path) -> Option<String> {
    let text = path.to_str().filter(|text| !text.contains('\0'))?;
    let slashes = text.len() - text.trim_start_matches('/').len();
    let root = match slashes {
        0 => "",
        2 => "//",
        _ => "/",
    };
    let body: Vec<&str> = text
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let joined = format!("{root}{}", body.join("/"));
    Some(if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    })
}

/// `Path.is_file()` / `is_dir()`: a path that is missing or of the other kind is `false`; any other failure of
/// `stat` raises in Python 3.12 and is `false` in 3.13, so it is left to Python.
fn is_kind(path: &Path, dir: bool) -> Facts<bool> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(if dir { meta.is_dir() } else { meta.is_file() }),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(_) => Err(OnlyPython),
    }
}

fn is_file(path: &Path) -> Facts<bool> {
    is_kind(path, false)
}

/// `Python truthiness of a JSON value`, as `bool(hooks.get(key))` reads it.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(items)) => !items.is_empty(),
    }
}

/// `configured`: which events the manifest lists. Empty when the file does not read as JSON with a `hooks` object
/// (Python catches `OSError`, `ValueError` and `AttributeError` there).
fn configured(manifest: &Path) -> Facts<Vec<(&'static str, bool)>> {
    let Some(text) = json::read_text(manifest) else {
        return Ok(Vec::new());
    };
    let Some(Value::Object(top)) = json::parse(&text).map_err(|_| OnlyPython)? else {
        return Ok(Vec::new());
    };
    let hooks = match top.get("hooks") {
        None => None, // `.get("hooks", {})`
        Some(Value::Object(hooks)) => Some(hooks),
        Some(_) => return Ok(Vec::new()), // `AttributeError` on a list, a string, a number or `null`
    };
    Ok(MANIFEST_EVENTS
        .iter()
        .map(|key| (*key, truthy(hooks.and_then(|map| map.get(*key)))))
        .collect())
}

/// `datetime.fromisoformat(t).isoformat()` for the times the hook log writes (`...Z`) and the same with an offset or
/// none; `None` for any other spelling (Python accepts more forms, and refuses some that look alike).
fn iso_stamp(text: &str) -> Option<String> {
    if !text.is_ascii() {
        return None; // before any byte slicing: a cut inside a multi-byte character would panic
    }
    let (stamp, offset) = match text.len() {
        19 => (text, ""),
        20 if text.ends_with('Z') => (&text[..19], "+00:00"),
        25 => (&text[..19], &text[19..]),
        _ => return None,
    };
    let bytes = stamp.as_bytes();
    let digits = |from: usize| {
        let pair = stamp.get(from..from + 2)?;
        pair.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| pair.parse::<u32>().ok())?
    };
    let shaped = bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':'
        && dates::iso_date(&stamp[..10]).is_ok_and(|day| day == stamp[..10]);
    if !shaped || digits(11)? > 23 || digits(14)? > 59 || digits(17)? > 59 {
        return None;
    }
    let zone = if offset.is_empty() {
        String::new()
    } else {
        let (sign, hours, minutes) = (offset.as_bytes()[0], offset.get(1..3)?, offset.get(4..6)?);
        let all_digits = [hours, minutes]
            .iter()
            .all(|pair| pair.bytes().all(|b| b.is_ascii_digit()));
        let (hours, minutes) = (hours.parse::<u32>().ok()?, minutes.parse::<u32>().ok()?);
        if !matches!(sign, b'+' | b'-')
            || offset.as_bytes()[3] != b':'
            || !all_digits
            || hours > 23
            || minutes > 59
        {
            return None;
        }
        if hours == 0 && minutes == 0 {
            "+00:00".to_owned() // `-00:00` is no offset either
        } else {
            offset.to_owned()
        }
    };
    Some(format!("{stamp}{zone}"))
}

/// `_hook_stamp` of one log line: `Ok(None)` when Python skips it.
fn hook_stamp(line: &str, host: Host) -> Facts<Option<(String, String)>> {
    let Some(Value::Object(record)) = json::parse(line).map_err(|_| OnlyPython)? else {
        return Ok(None);
    };
    if record.get("host").and_then(Value::as_str) != Some(host.name()) {
        return Ok(None);
    }
    let Some(hook) = record
        .get("hook")
        .and_then(Value::as_str)
        .filter(|hook| LOGGED_HOOKS.contains(hook))
    else {
        return Ok(None);
    };
    let Some(Value::String(time)) = record.get("t") else {
        return Ok(None); // a missing `t` or one that is no text raises, and Python skips the line
    };
    let stamp = iso_stamp(time).ok_or(OnlyPython)?;
    Ok(Some((hook.to_owned(), stamp)))
}

/// `_last_hook`: the newest stamp of `host` among the last lines of the hook log, `None` when there is none or the log
/// does not read (Python's `OSError` and `UnicodeError`).
fn last_hook(data: Option<&Path>, host: Host) -> Facts<Option<(String, String)>> {
    let Some(data) = data else { return Ok(None) };
    let Ok(bytes) = std::fs::read(data.join("hooks").join("log.jsonl")) else {
        return Ok(None);
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(None);
    };
    let text = py::universal_newlines(&text);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    for line in lines
        .iter()
        .skip(lines.len().saturating_sub(LOG_TAIL))
        .rev()
    {
        if let Some(stamp) = hook_stamp(line, host)? {
            return Ok(Some(stamp));
        }
    }
    Ok(None)
}

/// Whether a VS Code extension of Codex may hold a binary `find_codex` would pick: any
/// `~/.vscode*/extensions/openai.chatgpt-*` folder. Python picks the newest; this port does not.
fn vscode_codex_may_exist(env: &Env) -> Facts<bool> {
    let home = env.get("HOME").ok_or(OnlyPython)?; // `Path.home()` asks the account
    let names = |folder: &Path| -> Facts<Vec<String>> {
        match std::fs::read_dir(folder) {
            Ok(entries) => Ok(entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect()),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(Vec::new())
            }
            Err(_) => Err(OnlyPython),
        }
    };
    for editor in names(Path::new(home))?
        .into_iter()
        .filter(|name| name.starts_with(".vscode"))
    {
        let extensions = Path::new(home).join(editor).join("extensions");
        if names(&extensions)?
            .iter()
            .any(|name| name.starts_with("openai.chatgpt-"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `runner.find_codex(env)`: `MEM_CODEX` when it is an executable file, else `codex` on `PATH`, else the VS Code
/// extension's binary (left to Python).
fn find_codex(env: &Env, path: &str) -> Facts<Option<String>> {
    if let Some(chosen) = env.get("MEM_CODEX")
        && executables::is_executable(Path::new(chosen))
    {
        return Ok(Some(chosen.to_owned()));
    }
    if let Some(found) = on_path("codex", path, true)? {
        return Ok(Some(found));
    }
    if vscode_codex_may_exist(env)? {
        return Err(OnlyPython);
    }
    Ok(None)
}

/// `executables.resolve(name, path, allow_script=...)`, spelled as `str(Path)` does.
fn on_path(name: &str, path: &str, allow_script: bool) -> Facts<Option<String>> {
    executables::resolve(name, Some(path), allow_script)
        .map(|found| path_text(Path::new(&found)).ok_or(OnlyPython))
        .transpose()
}

fn optional_text(text: Option<String>) -> Json {
    text.map_or(Json::Null, Json::Str)
}

/// The Codex home the roles live under: `CODEX_HOME`, else `~/.codex`.
fn codex_home(env: &Env) -> Option<PathBuf> {
    env.get("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| env.get("HOME").map(|home| Path::new(home).join(".codex")))
}

fn obj(pairs: Vec<(&str, Json)>) -> Json {
    Json::Obj(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

/// The `hooks` block: the manifest of the host, what it lists, the last hook the log saw.
struct Plugin {
    root: Option<PathBuf>,
}

impl Plugin {
    fn hooks_dir(&self) -> Option<PathBuf> {
        self.root.as_ref().map(|root| root.join("hooks"))
    }

    /// `plugin_present`: the folder holds a manifest of either host.
    fn present(&self) -> Facts<bool> {
        let Some(dir) = self.hooks_dir() else {
            return Ok(false);
        };
        Ok(is_file(&dir.join("codex.json"))? || is_file(&dir.join("hooks.json"))?)
    }

    fn manifest(&self, host: Host) -> Option<PathBuf> {
        let name = if host == Host::Codex {
            "codex.json"
        } else {
            "hooks.json"
        };
        self.hooks_dir().map(|dir| dir.join(name))
    }
}

/// `cmd_diagnostics`: the report, or the reason it is Python's to print.
fn build(flag: Option<Host>, root_arg: Option<&str>, env: &Env) -> Facts<Json> {
    let host = host_of(flag, env);
    let plugin = Plugin {
        root: config::plugin_root(env),
    };
    let manifest = plugin.manifest(host);
    let manifest_file = match (&manifest, host) {
        (Some(path), Host::Claude | Host::Codex) => is_file(path)?.then_some(path),
        _ => None,
    };
    let configured = match (&manifest, host) {
        (Some(path), Host::Claude | Host::Codex) => configured(path)?,
        _ => Vec::new(),
    };
    let present = plugin.present()?;
    let plugin_path = match (&plugin.root, present) {
        (Some(root), true) => Some(path_text(root).ok_or(OnlyPython)?),
        _ => None,
    };
    let manifest_text = manifest_file
        .map(|path| path_text(path).ok_or(OnlyPython))
        .transpose()?;
    let home = codex_home(env);
    let mut roles = Vec::new();
    for name in ROLES {
        let installed = match &home {
            Some(home) => is_file(&home.join("agents").join(format!("{name}.toml")))?,
            None => false,
        };
        roles.push((name, Json::Bool(installed)));
    }
    let root = config::resolve_store(root_arg, env).map_err(|_| OnlyPython)?;
    let source = config::store_source_for(false, root_arg, env).map(|source| match source {
        StoreSource::Root => "--root",
        StoreSource::MemStore => "MEM_STORE",
        StoreSource::ConfigFile => "config file",
        StoreSource::Default => "default",
    });
    let readable = match &root {
        Some(root) => is_kind(root, true)? && platform_files::can_read_and_enter(root),
        None => false,
    };
    let store_path = root
        .as_deref()
        .map(|root| path_text(root).ok_or(OnlyPython))
        .transpose()?;
    let last = last_hook(config::data_dir(env).as_deref(), host)?
        .map_or(Json::Null, |(hook, time)| {
            obj(vec![("hook", Json::Str(hook)), ("time", Json::Str(time))])
        });
    let path = env.get_exact("PATH").unwrap_or_default();
    let mut result = vec![
        ("plugin_path", optional_text(plugin_path)),
        ("host", Json::Str(host.name().to_owned())),
        (
            "hooks",
            obj(vec![
                ("manifest", optional_text(manifest_text)),
                (
                    "configured",
                    obj(configured
                        .into_iter()
                        .map(|(key, listed)| (key, Json::Bool(listed)))
                        .collect()),
                ),
                ("trust", Json::Str("unknown".to_owned())),
                ("last_observed", last),
            ]),
        ),
        (
            "roles",
            obj(vec![
                ("installed", obj(roles)),
                ("session_visibility", Json::Str("unknown".to_owned())),
            ]),
        ),
        (
            "store",
            obj(vec![
                ("path", optional_text(store_path)),
                ("source", optional_text(source.map(str::to_owned))),
                ("readable", Json::Bool(readable)),
            ]),
        ),
        (
            "dependencies",
            obj(vec![
                ("uv", optional_text(on_path("uv", path, false)?)),
                ("claude", optional_text(on_path("claude", path, true)?)),
                ("codex", optional_text(find_codex(env, path)?)),
            ]),
        ),
    ];
    if host == Host::Unknown {
        result.push(("hint", Json::Str(HINT.to_owned())));
    }
    Ok(obj(result))
}

/// Runs `mem diagnostics` and returns its exit code; `None` when Python must answer.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["diagnostics"])?;
    if !cli::environment_is_text() {
        return None;
    }
    let env = Env::from_process();
    let host = match plan(rest, &env)? {
        Asked::Help => {
            let help = command().try_get_matches_from(["mem diagnostics", "--help"]);
            return Some(help.err().map_or(0, |error| cli::print_help(&error)));
        }
        Asked::Report { host } => host,
    };
    let text = build(host, root_arg, &env).ok()?.to_pretty() + "\n";
    Some(cli::emit(text.as_bytes(), b"").err().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::{Asked, Host, command, host_of, iso_stamp, parse, path_text, truthy};
    use clap::error::ErrorKind;
    use mem_core::config::Env;
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn a_non_ascii_stamp_of_any_length_is_skipped() {
        for text in [
            "2026-01-02T03:04:05\u{e9}+00:00",
            "2026-01-02T03:04:\u{e9}Z",
            "\u{e9}026-01-02T03:04:05Z",
        ] {
            assert_eq!(iso_stamp(text), None, "{text}");
        }
        assert_eq!(
            iso_stamp("2026-01-02T03:04:05Z").as_deref(),
            Some("2026-01-02T03:04:05+00:00")
        );
    }

    #[test]
    fn only_the_exact_spellings_are_native() {
        assert_eq!(parse(&[]), Some(Asked::Report { host: None }));
        assert_eq!(
            parse(&["--host", "codex"]),
            Some(Asked::Report {
                host: Some(Host::Codex)
            })
        );
        assert_eq!(parse(&["-h"]), Some(Asked::Help));
        for words in [
            vec!["--ho", "codex"],
            vec!["--host=codex"],
            vec!["--host", "other"],
            vec!["--host"],
            vec!["--host", "codex", "--host", "claude"],
            vec!["--"],
            vec!["extra"],
        ] {
            assert_eq!(parse(&words), None, "{words:?}");
        }
    }

    #[test]
    fn the_host_is_the_flag_then_mem_host_then_codex_thread() {
        let host = |flag, pairs: &[(&str, &str)]| {
            host_of(flag, &Env::from_pairs(pairs.iter().copied())).name()
        };
        assert_eq!(host(None, &[]), "unknown");
        assert_eq!(host(None, &[("CODEX_THREAD_ID", "t")]), "codex");
        assert_eq!(
            host(None, &[("MEM_HOST", "claude"), ("CODEX_THREAD_ID", "t")]),
            "claude"
        );
        assert_eq!(
            host(None, &[("MEM_HOST", "other"), ("CODEX_THREAD_ID", "t")]),
            "unknown"
        );
        assert_eq!(
            host(None, &[("MEM_HOST", ""), ("CODEX_THREAD_ID", "t")]),
            "codex"
        );
        assert_eq!(host(Some(Host::Claude), &[("MEM_HOST", "codex")]), "claude");
    }

    #[test]
    fn paths_print_as_pathlib_prints_them() {
        for (raw, printed) in [
            ("/a/b", "/a/b"),
            ("/a//b/", "/a/b"),
            ("/a/./b", "/a/b"),
            ("a/../b", "a/../b"),
            ("./a", "a"),
            ("", "."),
            ("./", "."),
            ("/", "/"),
            ("//", "//"),
            ("///x", "/x"),
            ("//x", "//x"),
        ] {
            assert_eq!(
                path_text(Path::new(raw)).as_deref(),
                Some(printed),
                "{raw:?}"
            );
        }
        assert_eq!(path_text(Path::new("a\0b")), None);
    }

    #[test]
    fn log_times_are_read_as_fromisoformat_reads_them() {
        for (raw, printed) in [
            ("2026-12-10T10:00:00Z", "2026-12-10T10:00:00+00:00"),
            ("2026-12-10T10:00:00+02:00", "2026-12-10T10:00:00+02:00"),
            ("2026-12-10T10:00:00-05:30", "2026-12-10T10:00:00-05:30"),
            ("2026-12-10T10:00:00-00:00", "2026-12-10T10:00:00+00:00"),
            ("2026-12-10T10:00:00", "2026-12-10T10:00:00"),
            ("2024-02-29T23:59:59Z", "2024-02-29T23:59:59+00:00"),
        ] {
            assert_eq!(iso_stamp(raw).as_deref(), Some(printed), "{raw}");
        }
        for raw in [
            "",
            "2026-12-10",
            "2026-12-10 10:00:00Z",
            "2026-12-10T10:00:00.5Z",
            "2026-02-30T10:00:00Z",
            "2026-12-10T24:00:00Z",
            "2026-12-10T10:60:00Z",
            "2026-12-10T10:00:60Z",
            "2026-12-10T10:00:00+24:00",
            "2026-12-10T10:00:00+02:60",
            "2026-12-10T10:00:00+0200",
            "2026-12-10T10:00:00*02:00",
            "2025-02-29T10:00:00Z",
            "0000-12-10T10:00:00Z",
            "2026-12-10T1\u{e9}:00:00Z",
        ] {
            assert_eq!(iso_stamp(raw), None, "{raw}");
        }
    }

    #[test]
    fn truthiness_is_python_s() {
        for (value, expected) in [
            (json!(null), false),
            (json!(false), false),
            (json!(0), false),
            (json!(0.0), false),
            (json!(""), false),
            (json!([]), false),
            (json!({}), false),
            (json!(true), true),
            (json!(2), true),
            (json!(-0.5), true),
            (json!("x"), true),
            (json!([0]), true),
            (json!({"a": 0}), true),
        ] {
            assert_eq!(truthy(Some(&value)), expected, "{value}");
        }
        assert!(!truthy(None));
    }

    #[test]
    fn help_names_the_host_option() {
        let error = command()
            .try_get_matches_from(["mem diagnostics", "--help"])
            .expect_err("help is an error value");
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        assert!(error.to_string().contains("--host"));
    }
}
