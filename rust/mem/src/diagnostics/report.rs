//! Mirrors `memory_cli/commands/diagnostics.py` (`cmd_diagnostics`).
//!
//! `mem [--root R] diagnostics [--host claude|codex]`, native: the JSON report of the host, the plugin manifest, the
//! Codex roles, the store, the last observed hook and the programs found on `PATH`. It only reads: no lock, no
//! folder, no write.
//!
//! The report never stops at something odd: a path it cannot look at, a manifest or log line it cannot read become
//! lines of `problems` (present only when there is one), which quote no text of the log.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use clap::{Arg, Command};
use mem_core::config::{self, Env, StoreSource};
use mem_core::platform::{executables, files as platform_files};
use mem_core::py::{self, dates, json};
use mem_core::usage::Json;
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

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

/// What the report could not look at or read, one line each, without repeats.
#[derive(Default)]
struct Problems(Vec<String>);

impl Problems {
    fn add(&mut self, line: String) {
        if !self.0.contains(&line) {
            self.0.push(line);
        }
    }
}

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
fn plan(rest: &[OsString]) -> Option<Asked> {
    // help is the native text everywhere; only the report itself defers on Windows
    parse(&cli::plain_words(rest)?)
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

/// `path` in its normal form (no empty or `.` components), `.` for nothing.
fn path_text(path: &Path) -> String {
    let normal: PathBuf = path
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    if normal.as_os_str().is_empty() {
        return ".".to_owned();
    }
    normal.to_string_lossy().into_owned()
}

/// Whether `path` is a folder (`dir`) or a file; what cannot be looked at is neither, and a problem.
fn is_kind(path: &Path, dir: bool, problems: &mut Problems) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) => {
            if dir {
                meta.is_dir()
            } else {
                meta.is_file()
            }
        }
        Err(error) => {
            if !matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) {
                problems.add(format!("cannot look at {}: {error}", path_text(path)));
            }
            false
        }
    }
}

fn is_file(path: &Path, problems: &mut Problems) -> bool {
    is_kind(path, false, problems)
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

/// `configured`: which events the manifest lists. Empty when the file does not read as JSON with a `hooks` object.
fn configured(manifest: &Path, problems: &mut Problems) -> Vec<(&'static str, bool)> {
    let top = json::read_text(manifest).map(|text| json::parse(&text));
    let Some(Ok(Some(Value::Object(top)))) = top else {
        problems.add(format!(
            "the manifest {} does not read as a JSON object",
            path_text(manifest)
        ));
        return Vec::new();
    };
    let hooks = match top.get("hooks") {
        None => None,
        Some(Value::Object(hooks)) => Some(hooks),
        Some(_) => {
            problems.add("the manifest's \"hooks\" is not an object".to_owned());
            return Vec::new();
        }
    };
    MANIFEST_EVENTS
        .iter()
        .map(|key| (*key, truthy(hooks.and_then(|map| map.get(*key)))))
        .collect()
}

/// `datetime.fromisoformat(t).isoformat()` for the times the hook log writes (`...Z`) and the same with an offset or
/// none; `None` for any other spelling (Python accepts more forms, and refuses some that look alike).
fn iso_stamp(text: &str) -> Option<String> {
    if !text.is_ascii() {
        return None; // before any byte slicing: a cut inside a multi-byte character would panic
    }
    if text.len() == 10 {
        // a date alone is its midnight
        return iso_stamp(&format!("{text}T00:00:00"));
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

/// `_hook_stamp` of one log line: `None` for a line that is not a hook record of `host`.
fn hook_stamp(line: &str, host: Host, problems: &mut Problems) -> Option<(String, String)> {
    let record = match json::parse(line) {
        Ok(Some(Value::Object(record))) => record,
        Ok(_) => return None,
        Err(_) => {
            problems.add("the hook log holds a line that cannot be read".to_owned());
            return None;
        }
    };
    if record.get("host").and_then(Value::as_str) != Some(host.name()) {
        return None;
    }
    let hook = record
        .get("hook")
        .and_then(Value::as_str)
        .filter(|hook| LOGGED_HOOKS.contains(hook))?;
    let Some(Value::String(time)) = record.get("t") else {
        return None;
    };
    let Some(stamp) = iso_stamp(time) else {
        problems.add("the hook log holds a time that cannot be read".to_owned());
        return None;
    };
    Some((hook.to_owned(), stamp))
}

/// `_last_hook`: the newest stamp of `host` among the last lines of the hook log.
fn last_hook(data: Option<&Path>, host: Host, problems: &mut Problems) -> Option<(String, String)> {
    let path = data?.join("hooks").join("log.jsonl");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                problems.add(format!("cannot read {}: {error}", path_text(&path)));
            }
            return None;
        }
    };
    let text = py::universal_newlines(&String::from_utf8_lossy(&bytes));
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    lines
        .iter()
        .skip(lines.len().saturating_sub(LOG_TAIL))
        .rev()
        .find_map(|line| hook_stamp(line, host, problems))
}

/// Says so when a VS Code extension of Codex may hold a binary this report did not pick: any
/// `~/.vscode*/extensions/openai.chatgpt-*` folder.
fn note_vscode_codex(env: &Env, problems: &mut Problems) {
    let Ok(home) = config::expand_user("~", env) else {
        return;
    };
    let mut names = |folder: &Path| -> Vec<String> {
        match std::fs::read_dir(folder) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .collect(),
            Err(error) => {
                if !matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) {
                    problems.add(format!("cannot search {}: {error}", path_text(folder)));
                }
                Vec::new()
            }
        }
    };
    let editors: Vec<String> = names(&home)
        .into_iter()
        .filter(|name| name.starts_with(".vscode"))
        .collect();
    let found = editors.iter().any(|editor| {
        names(&home.join(editor).join("extensions"))
            .iter()
            .any(|name| name.starts_with("openai.chatgpt-"))
    });
    if found {
        problems.add(
            "codex is not on the PATH; a VS Code extension may provide it (set MEM_CODEX to use it)"
                .to_owned(),
        );
    }
}

/// `runner.find_codex(env)`: `MEM_CODEX` when it is an executable file, else `codex` on `PATH`.
fn find_codex(env: &Env, path: &str, problems: &mut Problems) -> Option<String> {
    if let Some(chosen) = env.get("MEM_CODEX")
        && executables::is_executable(Path::new(chosen))
    {
        return Some(chosen.to_owned());
    }
    let found = on_path("codex", path, true);
    if found.is_none() {
        note_vscode_codex(env, problems);
    }
    found
}

/// `executables.resolve(name, path, allow_script=...)`, spelled as [`path_text`] does.
fn on_path(name: &str, path: &str, allow_script: bool) -> Option<String> {
    executables::resolve(name, Some(path), allow_script).map(|found| path_text(Path::new(&found)))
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
    fn present(&self, problems: &mut Problems) -> bool {
        self.hooks_dir().is_some_and(|dir| {
            is_file(&dir.join("codex.json"), problems) || is_file(&dir.join("hooks.json"), problems)
        })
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

/// `cmd_diagnostics`: the report.
fn build(flag: Option<Host>, root_arg: Option<&str>, env: &Env) -> Json {
    let mut problems = Problems::default();
    let host = host_of(flag, env);
    let plugin = Plugin {
        root: config::plugin_root(env),
    };
    let manifest = plugin
        .manifest(host)
        .filter(|_| matches!(host, Host::Claude | Host::Codex))
        .filter(|path| is_file(path, &mut problems));
    let configured = manifest
        .as_deref()
        .map(|path| configured(path, &mut problems))
        .unwrap_or_default();
    let present = plugin.present(&mut problems);
    let plugin_path = plugin.root.as_deref().filter(|_| present).map(path_text);
    let manifest_text = manifest.as_deref().map(path_text);
    let home = codex_home(env);
    let mut roles = Vec::new();
    for name in ROLES {
        let installed = home.as_ref().is_some_and(|home| {
            is_file(
                &home.join("agents").join(format!("{name}.toml")),
                &mut problems,
            )
        });
        roles.push((name, Json::Bool(installed)));
    }
    let root = config::resolve_store(root_arg, env).unwrap_or_else(|_| {
        problems.add("the store path cannot be resolved".to_owned());
        None
    });
    let source = config::store_source_for(false, root_arg, env).map(|source| match source {
        StoreSource::Root => "--root",
        StoreSource::MemStore => "MEM_STORE",
        StoreSource::ConfigFile => "config file",
        StoreSource::Default => "default",
    });
    let readable = root.as_deref().is_some_and(|root| {
        is_kind(root, true, &mut problems) && platform_files::can_read_and_enter(root)
    });
    let store_path = root.as_deref().map(path_text);
    let last = last_hook(config::data_dir(env).as_deref(), host, &mut problems)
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
                ("uv", optional_text(on_path("uv", path, false))),
                ("claude", optional_text(on_path("claude", path, true))),
                ("codex", optional_text(find_codex(env, path, &mut problems))),
            ]),
        ),
    ];
    if host == Host::Unknown {
        result.push(("hint", Json::Str(HINT.to_owned())));
    }
    if !problems.0.is_empty() {
        result.push((
            "problems",
            Json::List(problems.0.into_iter().map(Json::Str).collect()),
        ));
    }
    obj(result)
}

/// Runs `mem diagnostics` and returns its exit code.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["diagnostics"]).or_not_mine()?;
    let env = Env::from_process();
    let host = match plan(rest).or_unparsed(&["diagnostics"], rest)? {
        Asked::Help => return Ok(cli::help(command())),
        Asked::Report { host } => host,
    };
    if let Some(code) = cli::refuse_unreadable(&env, &["PATH"]) {
        return Ok(code);
    }
    let text = build(host, root_arg, &env).to_pretty() + "\n";
    Ok(cli::finish(text.as_bytes(), b"", 0))
}

#[cfg(test)]
mod tests {
    use super::{Asked, Host, command, host_of, iso_stamp, parse, truthy};
    use clap::error::ErrorKind;
    use mem_core::config::Env;
    use serde_json::json;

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

    #[cfg(unix)]
    #[test]
    fn paths_print_in_their_normal_form() {
        use super::path_text;
        use std::path::Path;
        for (raw, printed) in [
            ("/a/b", "/a/b"),
            ("/a//b/", "/a/b"),
            ("/a/./b", "/a/b"),
            ("a/../b", "a/../b"),
            ("./a", "a"),
            ("", "."),
            ("./", "."),
            ("/", "/"),
            ("///x", "/x"),
        ] {
            assert_eq!(path_text(Path::new(raw)), printed, "{raw:?}");
        }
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
            ("2026-12-10", "2026-12-10T00:00:00"),
        ] {
            assert_eq!(iso_stamp(raw).as_deref(), Some(printed), "{raw}");
        }
        for raw in [
            "",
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
