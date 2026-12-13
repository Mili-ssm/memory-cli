//! One Codex session: the binary, its argv and environment, and the process (`runner.find_codex`, `codex_model`,
//! `codex_command`, `codex_env`, `run_codex`, `codex_pass.token_cap`).

use super::{Env, auth};
use crate::headless::{Errors, Session, decode};
use crate::platform::{capture, executables, files};
use crate::py::{self, PyError, repr};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// `codex_pass.DEFAULT_TOKEN_CAP`.
const DEFAULT_TOKEN_CAP: i128 = 500_000;
/// A (model, effort) pair.
type Pair = (&'static str, &'static str);
/// `CODEX_MODELS`: (claude tier, effort) -> (codex model, codex effort).
const MODELS: [(Pair, Pair); 9] = [
    (("haiku", "low"), ("gpt-6-luna", "low")),
    (("haiku", "medium"), ("gpt-6-luna", "low")),
    (("haiku", "high"), ("gpt-6-luna", "medium")),
    (("sonnet", "low"), ("gpt-6-luna", "high")),
    (("sonnet", "medium"), ("gpt-6.1-terra", "low")),
    (("sonnet", "high"), ("gpt-6.1-terra", "medium")),
    (("opus", "low"), ("gpt-6.2-sol", "low")),
    (("opus", "medium"), ("gpt-6.2-sol", "low")),
    (("opus", "high"), ("gpt-6.2-sol", "medium")),
];
/// `headless.SESSION_VARS`.
const SESSION_VARS: [&str; 6] = [
    "CLAUDE_ENV_FILE",
    "CLAUDE_PID",
    "CLAUDE_PROJECT_DIR",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];

fn nonempty<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(name).map(String::as_str).filter(|v| !v.is_empty())
}

/// `Path(env.get("HOME") or Path.home())`.
pub(super) fn home(env: &Env) -> PathBuf {
    nonempty(env, "HOME").map_or_else(|| std::env::home_dir().unwrap_or_default(), PathBuf::from)
}

/// `openai.chatgpt-26.1120.41243-linux-x64` -> [26, 1120, 41243] (`_extension_version`).
fn extension_version(binary: &Path) -> Vec<u128> {
    let name = binary
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some(at) = name.find("openai.chatgpt-") else {
        return Vec::new();
    };
    name[at + "openai.chatgpt-".len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .split('.')
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .collect()
}

fn children(folder: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// `find_codex`: `MEM_CODEX` (an executable file), then `codex` on `PATH`, then the newest VS Code extension's
/// binary. Found at run time, never stored.
#[must_use]
pub fn find_codex(env: &Env) -> Option<String> {
    if let Some(chosen) = nonempty(env, "MEM_CODEX")
        && executables::is_executable(Path::new(chosen))
    {
        return Some(chosen.to_owned());
    }
    let path = env.get("PATH").map_or("", String::as_str);
    if let Some(found) = executables::resolve("codex", Some(path), true) {
        return Some(found);
    }
    let mut best: Option<(Vec<u128>, PathBuf)> = None;
    for editor in children(&home(env), ".vscode") {
        for extension in children(&editor.join("extensions"), "openai.chatgpt-") {
            for target in children(&extension.join("bin"), "") {
                for name in executables::candidates("codex", true) {
                    let binary = target.join(name);
                    if executables::is_executable(&binary) {
                        let version = extension_version(&binary);
                        if best.as_ref().is_none_or(|(top, _)| version > *top) {
                            best = Some((version, binary));
                        }
                    }
                }
            }
        }
    }
    best.map(|(_, binary)| binary.to_string_lossy().into_owned())
}

/// `codex_model`: the Codex (model, effort) of a session; no effort counts as `medium`.
///
/// # Errors
/// `ValueError` naming an unmapped pair.
pub fn codex_model(session: &Session) -> Result<(&'static str, &'static str), PyError> {
    let effort = session.effort.as_deref().unwrap_or("medium");
    MODELS
        .iter()
        .find(|((model, tier), _)| *model == session.model && *tier == effort)
        .map(|(_, pair)| *pair)
        .ok_or_else(|| {
            PyError::value(format!(
                "no Codex model for (model, effort) = ({}, {})",
                repr(&session.model),
                repr(effort)
            ))
        })
}

/// `codex_command`: the argv of a session, the prompt on stdin (`-`); `writes`: it writes a file in `run_dir`
/// (`workspace-write`), else the sandbox is `read-only`.
///
/// # Errors
/// The `ValueError` of [`codex_model`].
pub fn codex_command(
    session: &Session,
    codex: &str,
    run_dir: &Path,
    writes: bool,
) -> Result<Vec<String>, PyError> {
    let (model, effort) = codex_model(session)?;
    Ok([
        codex,
        "exec",
        "--json",
        "--ephemeral",
        "--ignore-user-config",
        "--disable",
        "hooks",
        "--skip-git-repo-check",
        "-s",
        if writes {
            "workspace-write"
        } else {
            "read-only"
        },
        "-C",
        &run_dir.to_string_lossy(),
        "-m",
        model,
        "-c",
        &format!("model_reasoning_effort={effort}"),
        "-",
    ]
    .map(str::to_owned)
    .to_vec())
}

/// `headless.session_env`: no `MEM_*`, no `CLAUDE_PLUGIN*`, no session variable, and a `PATH` without a folder that
/// holds `mem`.
#[must_use]
pub fn session_env(process: &Env) -> Env {
    let mut env: Env = process
        .iter()
        .filter(|(name, _)| {
            !name.starts_with("MEM_")
                && !name.starts_with("CLAUDE_PLUGIN")
                && !SESSION_VARS.contains(&name.as_str())
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let separator = if cfg!(windows) { ';' } else { ':' };
    let path = env
        .get("PATH")
        .map(String::as_str)
        .unwrap_or_default()
        .split(separator)
        .filter(|folder| {
            !folder.is_empty() && executables::find_in(Path::new(folder), "mem", true).is_none()
        })
        .collect::<Vec<_>>()
        .join(&separator.to_string());
    env.insert("PATH".to_owned(), path);
    executables::harden_env(&mut env);
    env
}

/// `codex_env`: `session_env` with HOME and the XDG folders inside `run_dir`, and a clean `CODEX_HOME` there that
/// holds only a link to the real `auth.json` (a private copy where the system refuses links).
///
/// # Errors
/// The folder or link error (a refused link is only forgiven on Windows).
pub fn codex_env(process: &Env, run_dir: &Path) -> io::Result<Env> {
    let mut env = session_env(process);
    let real = auth::real_home(process);
    let clean = run_dir.join("codex-home");
    files::mkdir_private(&clean, true)?;
    let link = clean.join("auth.json");
    let real_auth = real.join("auth.json");
    let linked = fs::symlink_metadata(&link).is_ok_and(|info| info.is_symlink());
    if real_auth.is_file() && !linked {
        auth::link_or_copy(&real_auth, &link)?;
    }
    env.insert(
        "CODEX_HOME".to_owned(),
        clean.to_string_lossy().into_owned(),
    );
    env.insert(
        "HOME".to_owned(),
        run_dir.join("home").to_string_lossy().into_owned(),
    );
    for (var, sub) in [
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_STATE_HOME", "state"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_CACHE_HOME", "cache"),
    ] {
        env.insert(
            var.to_owned(),
            run_dir.join("xdg").join(sub).to_string_lossy().into_owned(),
        );
    }
    Ok(env)
}

/// `codex_pass.token_cap`: `MEM_CODEX_TOKENS` when it is a positive integer (as `int()` reads one), else the default.
#[must_use]
pub fn token_cap(env: &Env) -> i128 {
    env.get("MEM_CODEX_TOKENS")
        .and_then(|text| py::int::int(text))
        .filter(|&value| value > 0)
        .unwrap_or(DEFAULT_TOKEN_CAP)
}

/// `codex_pass.over_cap`.
#[must_use]
pub fn over_cap(tokens: i64, env: &Env) -> bool {
    i128::from(tokens) >= token_cap(env)
}

/// `CodexRaw`: the session's text; no return code after a timeout (Python's `None`), a signal as its negative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexRaw {
    pub stdout: String,
    pub timed_out: bool,
    pub returncode: Option<i32>,
    /// Whether the session wrote anything to standard error.
    pub stderr: bool,
}

/// `_text`: UTF-8 with replacement and universal newlines (a Windows child writes CRLF).
fn text(bytes: &[u8]) -> String {
    decode(bytes, Errors::Replace, false)
        .unwrap_or_default()
        .replace("\r\n", "\n")
}

/// `run_codex`: the prompt on stdin, the output as text. A timeout returns the partial output.
///
/// # Errors
/// A launcher `cmd.exe` would re-read as syntax, or a spawn failure.
pub fn run_codex(
    cmd: &[String],
    prompt: &str,
    cwd: &Path,
    env: &Env,
    timeout: Duration,
    clock: &dyn Fn() -> Instant,
) -> io::Result<CodexRaw> {
    executables::refuse_unsafe_script(cmd)?;
    let done = capture::run_captured(cmd, cwd, env, Some(prompt.as_bytes()), timeout, clock)?;
    Ok(CodexRaw {
        stdout: text(&done.stdout),
        timed_out: done.timed_out,
        returncode: if done.timed_out {
            None
        } else {
            done.code.or(done.signal.map(|signal| -signal))
        },
        stderr: !text(&done.stderr).is_empty(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn the_token_cap_reads_a_positive_integer_as_python_does() {
        let cap = |value: &str| token_cap(&env(&[("MEM_CODEX_TOKENS", value)]));
        assert_eq!(cap(" 1_000 "), 1000);
        assert_eq!(cap("\u{0661}\u{0662}"), 12);
        assert_eq!(cap("+7"), 7);
        for odd in ["0", "-5", "x", "1__0", "_1", "1_", "", "1.5"] {
            assert_eq!(cap(odd), DEFAULT_TOKEN_CAP, "{odd:?}");
        }
        assert_eq!(token_cap(&env(&[])), DEFAULT_TOKEN_CAP);
    }

    /// `os.pathsep`, as `session_env` splits `PATH`.
    const SEP: char = if cfg!(windows) { ';' } else { ':' };

    #[test]
    fn the_session_env_drops_mem_and_the_session_variables() {
        let got = session_env(&env(&[
            ("MEM_STORE", "s"),
            ("CLAUDE_PLUGIN_ROOT", "p"),
            ("CLAUDE_PID", "1"),
            ("KEEP", "k"),
            ("PATH", &format!("/a{SEP}{SEP}/b")),
        ]));
        assert_eq!(got.get("KEEP").map(String::as_str), Some("k"));
        assert!(!got.contains_key("MEM_STORE") && !got.contains_key("CLAUDE_PLUGIN_ROOT"));
        assert!(!got.contains_key("CLAUDE_PID"));
        assert_eq!(got["PATH"], format!("/a{SEP}/b"));
    }

    #[test]
    fn the_command_maps_the_model_and_an_unmapped_pair_is_an_error() {
        let mut session = Session {
            claude: String::new(),
            prompt: String::new(),
            model: "haiku".to_owned(),
            settings: PathBuf::new(),
            effort: Some("medium".to_owned()),
            plugin_dir: None,
            tools: None,
            allowed: vec![],
            disallowed: vec![],
            max_budget: None,
            agent: None,
        };
        let cmd = codex_command(&session, "codex", Path::new("/w"), true).unwrap();
        assert_eq!(cmd[0..3], ["codex", "exec", "--json"]);
        assert_eq!(cmd.last().map(String::as_str), Some("-"));
        assert!(cmd.contains(&"gpt-6-luna".to_owned()));
        assert!(cmd.contains(&"model_reasoning_effort=low".to_owned()));
        let flag = |writes| {
            let cmd = codex_command(&session, "codex", Path::new("/w"), writes).unwrap();
            cmd[cmd.iter().position(|word| word == "-s").unwrap() + 1].clone()
        };
        assert_eq!(flag(true), "workspace-write");
        assert_eq!(flag(false), "read-only");
        session.model = "other".to_owned();
        assert_eq!(
            codex_model(&session).unwrap_err().message,
            "no Codex model for (model, effort) = ('other', 'medium')"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_session_past_its_timeout_is_killed_and_returns_its_partial_output() {
        let cmd = ["sh", "-c", "printf partial; sleep 30"].map(str::to_owned);
        let started = Instant::now();
        let raw = run_codex(
            &cmd,
            "prompt",
            Path::new("."),
            &env(&[("PATH", "/usr/bin:/bin")]),
            Duration::from_millis(300),
            &Instant::now,
        )
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the tree was not killed"
        );
        assert_eq!(
            raw,
            CodexRaw {
                stdout: "partial".to_owned(),
                timed_out: true,
                returncode: None,
                stderr: false,
            }
        );
    }
}
