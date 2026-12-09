//! The pure half of a session's start: its argv, where the prompt goes, and the environment it runs in
//! (`headless.py` `Session`, `command`, `_prompt_on_stdin`; `mem_child.py` `session_env`).

#![expect(
    clippy::implicit_hasher,
    reason = "a `HashMap` with the default hasher is what callers hold; a generic hasher would only add noise"
)]

use crate::platform::{WINDOWS, executables};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// `Session`: what one `claude -p` run needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub claude: String,
    pub prompt: String,
    pub model: String,
    pub settings: PathBuf,
    pub effort: Option<String>,
    pub plugin_dir: Option<PathBuf>,
    pub tools: Option<Vec<String>>,
    pub allowed: Vec<String>,
    pub disallowed: Vec<String>,
    pub max_budget: Option<f64>,
    pub agent: Option<String>,
}

fn flag(out: &mut Vec<String>, name: &str, value: Option<String>) {
    if let Some(value) = value {
        out.push(name.to_owned());
        out.push(value);
    }
}

fn values(out: &mut Vec<String>, name: &str, values: &[String]) {
    if !values.is_empty() {
        out.push(name.to_owned());
        out.extend_from_slice(values);
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// `command`: the argv of a session. The CLI reads flags by name, so the order is canonical.
#[must_use]
pub fn command(session: &Session) -> Vec<String> {
    let mut out: Vec<String> = ["-p", &session.prompt, "--model", &session.model]
        .map(str::to_owned)
        .into();
    out.insert(0, session.claude.clone());
    flag(&mut out, "--effort", session.effort.clone());
    flag(
        &mut out,
        "--plugin-dir",
        session.plugin_dir.as_deref().map(text),
    );
    out.extend(["--settings".to_owned(), text(&session.settings)]);
    out.extend(["--setting-sources", "project"].map(str::to_owned));
    flag(
        &mut out,
        "--tools",
        session.tools.as_ref().map(|tools| tools.join(",")),
    );
    out.push("--strict-mcp-config".to_owned());
    values(&mut out, "--allowedTools", &session.allowed);
    values(&mut out, "--disallowedTools", &session.disallowed);
    out.extend(
        [
            "--output-format",
            "stream-json",
            "--verbose",
            "--no-session-persistence",
        ]
        .map(str::to_owned),
    );
    flag(
        &mut out,
        "--max-budget-usd",
        session.max_budget.map(|budget| format!("{budget:.4}")),
    );
    flag(&mut out, "--agent", session.agent.clone());
    out
}

/// `permission_path`: an absolute `path` as Claude Code matches it in a `Read(...)`, `Write(...)` or `Edit(...)` rule:
/// `//` and the path in POSIX form, and on Windows `//c/Users/...` (drive letter lowercase). A rule with one `/` is
/// relative to the project.
#[must_use]
pub fn permission_path(path: &Path) -> String {
    permission_path_for(WINDOWS, path)
}

#[must_use]
pub fn permission_path_for(windows: bool, path: &Path) -> String {
    let text = text(path);
    if !windows {
        return format!("/{text}");
    }
    let mut chars = text.chars();
    let (first, second) = (chars.next(), chars.next());
    let text = match (first, second) {
        (Some(drive), Some(':')) => {
            format!("/{}{}", drive.to_lowercase(), &text[drive.len_utf8() + 1..])
        }
        _ => text,
    };
    format!("/{}", text.replace('\\', "/"))
}

/// `_prompt_on_stdin`: for a Windows `.cmd`/`.bat` launcher (npm's `claude.cmd`), `cmd` without the `-p` prompt and
/// that prompt (`cmd.exe` cuts an argument at its first newline). Any other `cmd` comes back unchanged with `None`.
#[must_use]
pub fn prompt_on_stdin(cmd: &[String]) -> (Vec<String>, Option<String>) {
    prompt_on_stdin_for(WINDOWS, cmd)
}

#[must_use]
pub fn prompt_on_stdin_for(windows: bool, cmd: &[String]) -> (Vec<String>, Option<String>) {
    let unchanged = || (cmd.to_vec(), None);
    let Some(program) = cmd.first() else {
        return unchanged();
    };
    if !executables::is_script_for(windows, Path::new(program)) {
        return unchanged();
    }
    let Some(flag_at) = cmd
        .iter()
        .skip(1)
        .position(|arg| arg == "-p")
        .map(|i| i + 1)
    else {
        return unchanged();
    };
    let at = flag_at + 1;
    if at >= cmd.len() {
        return unchanged();
    }
    let mut rest = cmd.to_vec();
    let prompt = rest.remove(at);
    (rest, Some(prompt))
}

/// `mem_child.session_env`: the environment of a driver's sessions and `mem` calls, aimed at `store` only. `base`
/// is the process environment; `extra` are the driver's own additions (settle adds `MEM_MEMORIES`), applied last.
/// The installed plugin's `bin/` (a PATH folder under `/plugins/cache/`) is dropped so the sessions run this
/// plugin's `mem`.
#[must_use]
pub fn mem_child_env(
    base: &HashMap<String, String>,
    store: &Path,
    extra: &[(&str, &str)],
) -> HashMap<String, String> {
    mem_child_env_for(WINDOWS, base, store, extra)
}

#[must_use]
pub fn mem_child_env_for(
    windows: bool,
    base: &HashMap<String, String>,
    store: &Path,
    extra: &[(&str, &str)],
) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = base
        .iter()
        .filter(|(name, _)| {
            !matches!(name.as_str(), "MEM_STORE" | "MEM_MEMORIES" | "MEM_PROJECT")
                && !name.starts_with("CLAUDE_PLUGIN_OPTION_")
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let separator = if windows { ';' } else { ':' };
    let path = env
        .get("PATH")
        .map(String::as_str)
        .unwrap_or_default()
        .split(separator)
        .filter(|folder| !folder.replace('\\', "/").contains("/plugins/cache/"))
        .collect::<Vec<_>>()
        .join(&separator.to_string());
    env.insert("PATH".to_owned(), path);
    env.insert("MEM_STORE".to_owned(), text(store));
    for (name, value) in extra {
        env.insert((*name).to_owned(), (*value).to_owned());
    }
    executables::harden_env_for(windows, &mut env);
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn minimal() -> Session {
        Session {
            claude: "claude".into(),
            prompt: "do it".into(),
            model: "sonnet".into(),
            settings: PathBuf::from("s.json"),
            effort: None,
            plugin_dir: None,
            tools: None,
            allowed: vec![],
            disallowed: vec![],
            max_budget: None,
            agent: None,
        }
    }

    #[test]
    fn minimal_argv_in_the_canonical_order() {
        assert_eq!(
            command(&minimal()),
            strings(&[
                "claude",
                "-p",
                "do it",
                "--model",
                "sonnet",
                "--settings",
                "s.json",
                "--setting-sources",
                "project",
                "--strict-mcp-config",
                "--output-format",
                "stream-json",
                "--verbose",
                "--no-session-persistence",
            ])
        );
    }

    #[test]
    fn every_option_lands_where_python_puts_it() {
        let session = Session {
            effort: Some("high".into()),
            plugin_dir: Some(PathBuf::from("plug")),
            tools: Some(strings(&["Read", "Bash"])),
            allowed: strings(&["Read(a)", "Write(b)"]),
            disallowed: strings(&["Bash(rm)"]),
            max_budget: Some(0.5),
            agent: Some("ag".into()),
            ..minimal()
        };
        assert_eq!(
            command(&session),
            strings(&[
                "claude",
                "-p",
                "do it",
                "--model",
                "sonnet",
                "--effort",
                "high",
                "--plugin-dir",
                "plug",
                "--settings",
                "s.json",
                "--setting-sources",
                "project",
                "--tools",
                "Read,Bash",
                "--strict-mcp-config",
                "--allowedTools",
                "Read(a)",
                "Write(b)",
                "--disallowedTools",
                "Bash(rm)",
                "--output-format",
                "stream-json",
                "--verbose",
                "--no-session-persistence",
                "--max-budget-usd",
                "0.5000",
                "--agent",
                "ag",
            ])
        );
    }

    #[test]
    fn an_empty_tool_list_is_still_a_flag() {
        let session = Session {
            tools: Some(vec![]),
            ..minimal()
        };
        assert!(
            command(&session)
                .windows(2)
                .any(|pair| pair == ["--tools", ""])
        );
    }

    #[test]
    fn a_script_launcher_gets_the_prompt_on_stdin() {
        let cmd = strings(&["C:\\npm\\claude.cmd", "-p", "line\none", "--model", "m"]);
        let (rest, prompt) = prompt_on_stdin_for(true, &cmd);
        assert_eq!(
            rest,
            strings(&["C:\\npm\\claude.cmd", "-p", "--model", "m"])
        );
        assert_eq!(prompt.as_deref(), Some("line\none"));
    }

    #[test]
    fn other_commands_keep_their_prompt_in_argv() {
        let cmd = strings(&["claude.cmd", "-p", "x"]);
        assert_eq!(prompt_on_stdin_for(false, &cmd), (cmd.clone(), None));
        let exe = strings(&["claude.exe", "-p", "x"]);
        assert_eq!(prompt_on_stdin_for(true, &exe), (exe.clone(), None));
        let no_flag = strings(&["claude.cmd", "--model", "m"]);
        assert_eq!(prompt_on_stdin_for(true, &no_flag), (no_flag.clone(), None));
        let last = strings(&["claude.cmd", "-p"]);
        assert_eq!(prompt_on_stdin_for(true, &last), (last.clone(), None));
    }

    fn base() -> HashMap<String, String> {
        [
            ("MEM_STORE", "old"),
            ("MEM_MEMORIES", "m"),
            ("MEM_PROJECT", "p"),
            ("MEM_OTHER", "kept"),
            ("CLAUDE_PLUGIN_OPTION_X", "1"),
            ("CLAUDE_PLUGIN_ROOT", "kept"),
            ("PATH", "/a:/home/u/.claude/plugins/cache/mem/bin:/b"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
    }

    #[test]
    fn the_env_aims_at_the_store_and_drops_the_plugin_bin() {
        let env = mem_child_env_for(
            false,
            &base(),
            Path::new("/st"),
            &[("MEM_MEMORIES", "/st/m")],
        );
        assert_eq!(env["MEM_STORE"], "/st");
        assert_eq!(env["MEM_MEMORIES"], "/st/m");
        assert_eq!(env["PATH"], "/a:/b");
        assert_eq!(env["MEM_OTHER"], "kept");
        assert_eq!(env["CLAUDE_PLUGIN_ROOT"], "kept");
        assert!(!env.contains_key("MEM_PROJECT"));
        assert!(!env.contains_key("CLAUDE_PLUGIN_OPTION_X"));
        assert!(!env.contains_key(executables::NO_CWD_EXE));
    }

    #[test]
    fn windows_paths_and_hardening() {
        let mut windows = base();
        windows.insert(
            "PATH".into(),
            "C:\\a;C:\\Users\\u\\.claude\\plugins\\cache\\mem\\bin;;C:\\b".into(),
        );
        let env = mem_child_env_for(true, &windows, Path::new("S"), &[]);
        assert_eq!(env["PATH"], "C:\\a;;C:\\b");
        assert_eq!(env[executables::NO_CWD_EXE], "1");
    }

    #[test]
    fn a_missing_path_becomes_empty() {
        let env = mem_child_env_for(false, &HashMap::new(), Path::new("/st"), &[]);
        assert_eq!(env["PATH"], "");
    }
}
