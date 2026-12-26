//! What the Codex host changes before a hook runs (`hooks/codex_options.py`, `options.apply_host_options`; ADR 0038).
//!
//! Codex sets no `CLAUDE_PLUGIN_OPTION_*` variables, so each option is read from the file `agent-memory/<name>` under
//! the config folder (first line, stripped; a missing, unreadable, non-UTF-8 or blank file adds nothing). A variable
//! that is set and not empty wins. After this step the handlers run as for Claude, except where Python branches on
//! the host. Also here: the line the session text gets where Codex has no `mem` command (`commands/hooks.py`).

use super::paths;
use mem::installation;
use mem_core::config::{self, Env};
use mem_core::platform::{WINDOWS, executables};
use mem_core::py;
use std::path::Path;

/// `CODEX_OPTION_NAMES`: the plugin's options except `store` and `runner`, whose files the engine reads itself.
const NAMES: [&str; 13] = [
    "memories",
    "auto_curation",
    "auto_curation_budget",
    "auto_curation_threshold",
    "auto_settle",
    "auto_settle_minutes",
    "auto_capture",
    "auto_reword",
    "loaded_rules",
    "rules_layout",
    "auto_capture_budget",
    "offload_table",
    "research_depth",
];

fn variable(name: &str) -> String {
    format!("CLAUDE_PLUGIN_OPTION_{}", name.to_ascii_uppercase())
}

/// The option `name`: its variable when that is set and not empty, else the first line of its file.
pub(super) fn option(env: &Env, name: &str) -> Option<String> {
    if let Some(set) = env.get(&variable(name)) {
        return Some(set.to_owned());
    }
    let line = config::config_line(env, name);
    let value = line.as_deref().map_or("", py::strip);
    // a NUL fits no environment variable: the option counts as unset
    (!value.is_empty() && !value.contains('\0')).then(|| value.to_owned())
}

/// `env` with the options the config files add.
fn options(env: &Env) -> Env {
    let mut out = env.clone();
    for name in NAMES {
        if let Some(value) = option(env, name) {
            out.set(&variable(name), &value);
        }
    }
    out
}

/// `apply_host_options("codex")`: [`options`] with the host marked for the engine and the children.
pub(super) fn applied(env: &Env) -> Env {
    let mut out = options(env);
    out.set("MEM_HOST", "codex");
    out
}

/// What follows the session text when `MEM_HOST` is `codex` and no `mem` command resolves on `PATH`: how to run it
/// by its absolute path (`shell_mem`: the plugin's `bin/mem`, else the `mem` beside the interpreter, else the bare
/// name). Empty otherwise.
pub(in crate::hooks) fn mem_note(env: &Env) -> String {
    let path = env.get_exact("PATH").unwrap_or_default();
    if env.get_exact("MEM_HOST") != Some("codex")
        || executables::resolve("mem", Some(path), true).is_some()
    {
        return String::new();
    }
    let command = config::plugin_root(env).map_or_else(
        || beside_interpreter(env).unwrap_or_else(|| "mem".to_owned()),
        |root| paths::spelled(&root.join("bin").join("mem")),
    );
    format!(
        "\nmemory: mem is not installed as a command; run it as {}, or install the CLI once: uv tool install memory-cli",
        py::shlex_quote(&command)
    )
}

/// The `mem` next to the interpreter of this installation.
fn beside_interpreter(env: &Env) -> Option<String> {
    beside(installation::interpreter(env)?.parent()?)
}

/// `shell_mem`'s look beside the interpreter in `folder`: on Windows a program or script `mem` there or in its
/// `Scripts`, elsewhere a file named `mem`.
fn beside(folder: &Path) -> Option<String> {
    let found = if WINDOWS {
        executables::find_in(folder, "mem", true)
            .or_else(|| executables::find_in(&folder.join("Scripts"), "mem", true))
    } else {
        Some(folder.join("mem")).filter(|file| file.is_file())
    };
    found.map(|file| paths::spelled(&file))
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::{beside, paths};

    #[test]
    fn mem_beside_the_interpreter_is_a_program_or_a_script_here_then_in_scripts() {
        let dir = tempfile::tempdir().expect("temp dir");
        let scripts = dir.path().join("Scripts");
        std::fs::create_dir(&scripts).expect("Scripts");
        std::fs::write(dir.path().join("mem"), "not a program here").expect("write");
        assert_eq!(beside(dir.path()), None);
        for file in [
            scripts.join("mem.cmd"),
            scripts.join("mem.exe"),
            dir.path().join("mem.bat"),
        ] {
            std::fs::write(&file, "").expect("write");
            assert_eq!(beside(dir.path()), Some(paths::spelled(&file)));
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{applied, mem_note, options};
    use mem_core::config::Env;

    fn machine(files: &[(&str, &[u8])]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().expect("temp dir");
        let folder = dir.path().join("agent-memory");
        std::fs::create_dir(&folder).expect("config folder");
        for (name, content) in files {
            std::fs::write(folder.join(name), content).expect("option file");
        }
        let base = dir.path().to_str().expect("utf-8").to_owned();
        (dir, base)
    }

    #[test]
    fn each_option_is_the_stripped_first_line_of_its_file_unless_the_variable_holds_one() {
        let (_dir, base) = machine(&[
            ("auto_capture", b"  true \r\nfalse\n"),
            ("auto_settle", b"   \ntrue\n"),
            ("memories", b"\xff\n"),
            ("rules_layout", b"digest\n"),
            ("research_depth", b"deep"),
            ("store", b"/elsewhere\n"),
        ]);
        let env = Env::from_pairs([
            ("XDG_CONFIG_HOME", base.as_str()),
            ("CLAUDE_PLUGIN_OPTION_RULES_LAYOUT", "grouped"),
            ("CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH", ""),
        ]);
        let out = options(&env);
        for (name, value) in [
            ("AUTO_CAPTURE", Some("true")),
            ("AUTO_SETTLE", None),
            ("MEMORIES", None),
            ("RULES_LAYOUT", Some("grouped")),
            ("RESEARCH_DEPTH", Some("deep")),
            ("STORE", None),
        ] {
            let variable = format!("CLAUDE_PLUGIN_OPTION_{name}");
            assert_eq!(out.get_exact(&variable), value, "{name}");
        }
        assert_eq!(out.get_exact("MEM_HOST"), None);
        let marked = applied(&env);
        assert_eq!(marked.get_exact("MEM_HOST"), Some("codex"));
    }

    #[test]
    fn a_value_no_environment_takes_is_unset() {
        let (_dir, base) = machine(&[("memories", b"a\0b\n")]);
        let out = applied(&Env::from_pairs([("XDG_CONFIG_HOME", base.as_str())]));
        assert_eq!(out.get_exact("CLAUDE_PLUGIN_OPTION_MEMORIES"), None);
    }

    #[test]
    fn the_command_is_named_only_on_codex_without_mem_on_the_path() {
        let dir = tempfile::tempdir().expect("temp dir");
        let plugin = dir.path().join("a plugin");
        std::fs::create_dir_all(plugin.join("hooks")).expect("hooks folder");
        let plugin = plugin.to_str().expect("utf-8");
        let mut env = Env::from_pairs([("PATH", ""), ("MEM_PLUGIN_ROOT", plugin)]);
        assert_eq!(mem_note(&env), "");
        env.set("MEM_HOST", "codex");
        let note = mem_note(&env);
        assert!(
            note.contains(&format!("run it as '{plugin}/bin/mem', or install")),
            "{note}"
        );
    }

    #[test]
    fn the_options_are_the_ones_python_names() {
        let python = include_str!("../../../../../memory_cli/hooks/codex_options.py");
        let list = python
            .split_once("\nCODEX_OPTION_NAMES = (")
            .and_then(|(_, rest)| rest.split_once("\n)"))
            .expect("the list")
            .0;
        let names: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
        assert_eq!(super::NAMES.to_vec(), names);
    }
}
