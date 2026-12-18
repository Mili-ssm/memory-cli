//! `mem hook offload-policy`: `hooks/offload_policy.py`. Prints the plugin's offload table
//! (`<plugin>/user-config/offload-policy.md`) as plain output, which the host adds to the context; nothing, and exit
//! 0, when the option is off, an eval runs, the owner's own file already holds the table or the policy file is missing.
//! Codex: opt-in, and the table is adapted to the roles Codex installs.
//!
//! Bytes in, bytes out: the file is read as bytes and written as bytes, with no newline translation on any platform.

use mem_core::config::{self, Env};
use mem_core::py;
use std::path::{Path, PathBuf};

const HEADING: &[u8] = b"### Offload policy: memory plugin (main conversation only)";
const OPTION: &str = "CLAUDE_PLUGIN_OPTION_OFFLOAD_TABLE";
const OPTION_FILE: &str = "offload_table";
const PLUGIN_ROOT_VARIABLES: [&str; 3] = ["MEM_PLUGIN_ROOT", "CLAUDE_PLUGIN_ROOT", "PLUGIN_ROOT"];
const ROLE_PREFIX: (&[u8], &[u8]) = (b"memory:memory-", b"memory-");
/// The first match of a line, in this order (the `sed` expressions of the bash hook).
const FIRST_MATCH: [(&[u8], &[u8]); 2] = [
    (
        b", in the background (when the owner asked, wait for its card before answering); ask it follow-up questions with `SendMessage`",
        b" (when the owner asked, wait for its card before answering)",
    ),
    (
        b", in the background, without asking first",
        b", without asking first",
    ),
];
const CODEX_TAIL: &[u8] =
    b"\nUse a listed role when available. If it is unavailable, do that work inline with mem.\n";

/// The variables the hook reads (its own and those of `config::config_line`): one whose value is not text is read by
/// Python as its bytes, which this port does not hold.
const READS: [&str; 11] = [
    "MEM_PLUGIN_ROOT",
    "CLAUDE_PLUGIN_ROOT",
    "PLUGIN_ROOT",
    OPTION,
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_EVAL_CONFINED",
    "EVAL_OFFLOAD_HOOK",
    "HOME",
    "XDG_CONFIG_HOME",
    "LOCALAPPDATA",
];

/// Whether a variable the hook reads holds bytes that are not text: Python then answers.
pub(crate) fn needs_python(env: &Env) -> bool {
    READS.iter().any(|name| env.is_unreadable(name))
}

/// `haystack` with `old` replaced by `new` at its first match (`count=1`), or every match.
fn replace(haystack: &[u8], old: &[u8], new: &[u8], all: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(haystack.len());
    let mut rest = haystack;
    while let Some(at) = rest.windows(old.len()).position(|window| window == old) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(new);
        rest = &rest[at + old.len()..];
        if !all {
            break;
        }
    }
    out.extend_from_slice(rest);
    out
}

/// The rewrites of the bash hook's `sed`: Codex roles have no `memory:` prefix and no background or `SendMessage`.
fn adapt(policy: &[u8]) -> Vec<u8> {
    let lines: Vec<Vec<u8>> = policy
        .split(|b| *b == b'\n')
        .map(|line| {
            let mut line = replace(line, ROLE_PREFIX.0, ROLE_PREFIX.1, true);
            for (old, new) in FIRST_MATCH {
                line = replace(&line, old, new, false);
            }
            line
        })
        .collect();
    lines.join(&b'\n')
}

/// `folder/name` has the table heading as an exact line (`grep -qxF`).
fn holds_heading(folder: Option<PathBuf>, name: &str) -> bool {
    folder
        .and_then(|folder| std::fs::read(folder.join(name)).ok())
        .is_some_and(|text| text.split(|b| *b == b'\n').any(|line| line == HEADING))
}

/// The variable when set and not empty, else `~/<default>` (`None` without `HOME`).
fn config_folder(env: &Env, variable: &str, default: &str) -> Option<PathBuf> {
    match (env.get(variable), env.get("HOME")) {
        (Some(folder), _) => Some(PathBuf::from(folder)),
        (None, Some(home)) => Some(Path::new(home).join(default)),
        (None, None) => None,
    }
}

/// The option on Codex: the variable, else the first line of its config file, stripped, when that is not blank.
fn codex_option(env: &Env) -> Option<String> {
    if let Some(value) = env.get(OPTION) {
        return Some(value.to_owned());
    }
    config::config_line(env, OPTION_FILE)
        .map(|line| py::strip(&line).to_owned())
        .filter(|value| !value.is_empty())
}

/// Codex: opt-in (the option is `true`), and the owner's `AGENTS.md` does not already hold the table.
fn silent_on_codex(env: &Env) -> bool {
    codex_option(env).as_deref() != Some("true")
        || holds_heading(config_folder(env, "CODEX_HOME", ".codex"), "AGENTS.md")
}

/// Claude: the option is `false`, an eval runs without the `on` switch, or the owner's `CLAUDE.md` holds the table.
fn silent_on_claude(env: &Env) -> bool {
    env.get(OPTION) == Some("false")
        || (env.get_exact("CLAUDE_CODE_EVAL_CONFINED").is_some()
            && env.get("EVAL_OFFLOAD_HOOK") != Some("on"))
        || holds_heading(
            config_folder(env, "CLAUDE_CONFIG_DIR", ".claude"),
            "CLAUDE.md",
        )
}

/// What the hook prints for `host` (`codex` or `claude`).
pub(crate) fn output(env: &Env, codex: bool) -> Vec<u8> {
    let root = PLUGIN_ROOT_VARIABLES
        .iter()
        .find_map(|name| env.get(name))
        .map(PathBuf::from);
    let policy = root
        .and_then(|root| std::fs::read(root.join("user-config").join("offload-policy.md")).ok());
    let Some(policy) = policy else {
        return Vec::new();
    };
    if if codex {
        silent_on_codex(env)
    } else {
        silent_on_claude(env)
    } {
        return Vec::new();
    }
    if codex {
        let mut text = adapt(&policy);
        text.extend_from_slice(CODEX_TAIL);
        text
    } else {
        policy
    }
}

#[cfg(test)]
mod tests {
    use super::{READS, adapt, needs_python, output};
    use mem_core::config::Env;
    use std::path::Path;

    const POLICY: &[u8] = b"| a | `memory:memory-status-checker`, in the background, without asking first |\r\n\
        | b | `memory:memory-researcher`, in the background (when the owner asked, wait for its card before answering); ask it follow-up questions with `SendMessage` | x, in the background, without asking first, in the background, without asking first\n\xff\xfe";

    fn plugin(dir: &Path) -> String {
        std::fs::create_dir_all(dir.join("user-config")).expect("folder");
        std::fs::write(dir.join("user-config/offload-policy.md"), POLICY).expect("policy");
        dir.to_str().expect("utf-8 path").to_owned()
    }

    #[test]
    fn adapts_roles_and_keeps_every_other_byte() {
        let text = adapt(POLICY);
        let want: &[u8] = b"| a | `memory-status-checker`, without asking first |\r\n\
        | b | `memory-researcher` (when the owner asked, wait for its card before answering) | x, without asking first, in the background, without asking first\n\xff\xfe";
        assert_eq!(text, want);
    }

    #[test]
    fn claude_prints_the_file_as_it_is_unless_the_option_says_no() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = plugin(dir.path());
        let home = dir.path().join("home");
        let env = |pairs: &[(&str, &str)]| {
            let mut all = vec![
                ("PLUGIN_ROOT", root.as_str()),
                ("HOME", home.to_str().expect("utf-8 path")),
            ];
            all.extend_from_slice(pairs);
            Env::from_pairs(all)
        };
        assert_eq!(output(&env(&[]), false), POLICY);
        assert_eq!(output(&env(&[(super::OPTION, "false")]), false), b"");
        assert_eq!(
            output(&env(&[("CLAUDE_CODE_EVAL_CONFINED", "")]), false),
            b""
        );
        assert_eq!(
            output(
                &env(&[
                    ("CLAUDE_CODE_EVAL_CONFINED", ""),
                    ("EVAL_OFFLOAD_HOOK", "on")
                ]),
                false
            ),
            POLICY
        );
        std::fs::create_dir_all(home.join(".claude")).expect("folder");
        std::fs::write(
            home.join(".claude/CLAUDE.md"),
            "x\n### Offload policy: memory plugin (main conversation only)\ny\n",
        )
        .expect("owner file");
        assert_eq!(output(&env(&[]), false), b"");
        assert_eq!(output(&Env::default(), false), b"");
    }

    #[test]
    fn codex_is_opt_in_and_reads_its_option_from_the_config_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = plugin(dir.path());
        let config = dir.path().join("config");
        std::fs::create_dir_all(config.join("agent-memory")).expect("folder");
        let env = |option: Option<&str>| {
            let mut all = vec![
                ("MEM_PLUGIN_ROOT", root.as_str()),
                ("XDG_CONFIG_HOME", config.to_str().expect("utf-8 path")),
                ("HOME", dir.path().to_str().expect("utf-8 path")),
            ];
            if let Some(value) = option {
                all.push((super::OPTION, value));
            }
            Env::from_pairs(all)
        };
        assert_eq!(output(&env(None), true), b"");
        std::fs::write(
            config.join("agent-memory/offload_table"),
            "  true \nignored\n",
        )
        .expect("file");
        let mut want = adapt(POLICY);
        want.extend_from_slice(super::CODEX_TAIL);
        assert_eq!(output(&env(None), true), want);
        assert_eq!(output(&env(Some("false")), true), b"");
    }

    #[test]
    fn only_an_unreadable_variable_it_reads_needs_python() {
        use std::ffi::OsString;
        let env = |name: &str| {
            Env::from_vars(
                false,
                [(OsString::from(name), OsString::from("x"))]
                    .into_iter()
                    .chain([(OsString::from("BAD"), unreadable())]),
            )
        };
        assert!(!needs_python(&env("HOME")));
        for name in READS {
            let one = Env::from_vars(false, [(OsString::from(name), unreadable())]);
            assert!(needs_python(&one), "{name}");
        }
        let other = Env::from_vars(false, [(OsString::from("NOT_READ"), unreadable())]);
        assert!(!needs_python(&other));
    }

    #[cfg(unix)]
    fn unreadable() -> std::ffi::OsString {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(b"a\xff".to_vec())
    }
    #[cfg(windows)]
    fn unreadable() -> std::ffi::OsString {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[0x61, 0xd800])
    }
}
