//! `mem hook session-end` on the Claude host: the port of `hooks/session_end.py` (the hook, not its `--tail`). Silent,
//! always exit 0. In order, as Python: the store env (`session_start_sync::exported`), the input (read to its end or
//! 2 s), then with the option `auto_capture` exactly `true` `mem-capture auto --trigger session-end [--claude PATH]`
//! detached with the input on its standard input, then ONE detached `mem hook session-end --tail [--claude PATH]
//! [--auto] [--settle]` with its input closed. The tail (the commit, then `mem-auto` and `mem-settle` started
//! together) is what Python's own child runs: `<python> -m memory_cli hook ...` is Python's, so `--tail` called here
//! goes to Python, which starts the same children.
//!
//! The Codex host reads its options from config files (Python's). Where the store spelling or the interpreter of the
//! installation is not known exactly the call goes to Python before standard input is read (`run` returns `None`).

use super::detached;
use super::input;
use super::session_start_sync::exported;
use mem::installation;
use mem_core::config::Env;
use mem_core::platform::executables::find_claude;

const AUTO_CAPTURE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE";
const AUTO_CURATION: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION";
const AUTO_SETTLE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE";
const RUNNER: &str = "CLAUDE_PLUGIN_OPTION_RUNNER";
const TAIL: &str = "--tail";

/// Whether the call is the detached tail, which Python runs (`words` follows the event).
pub(super) fn is_tail(words: &[&str]) -> bool {
    super::positional(words).first() == Some(&TAIL)
}

fn is_true(env: &Env, name: &str) -> bool {
    env.get_exact(name) == Some("true")
}

/// The words of `_tail_command` after `hook session-end`: `--tail`, the `claude` path, which runs follow.
fn tail_arguments<'a>(env: &'a Env, claude: &'a str) -> Vec<&'a str> {
    let mut args = vec!["hook", "session-end", TAIL];
    if !claude.is_empty() {
        args.extend(["--claude", claude]);
    }
    if env.get_exact("MEM_STORE").is_some_and(|s| !s.is_empty()) {
        if is_true(env, AUTO_CURATION) {
            args.push("--auto");
        }
        if is_true(env, AUTO_SETTLE) {
            args.push("--settle");
        }
    }
    args
}

/// Runs the handler; `None` when Python must (nothing was read, started or written).
pub(super) fn run(env: &Env) -> Option<()> {
    let exported = exported(env)?;
    let install = installation::install(&exported)?;
    let raw = input::decode(&input::read_stdin(input::DEADLINE));
    let claude = find_claude(exported.vars());
    let runner = exported.get_exact(RUNNER).unwrap_or_default();
    let extra = [("MEM_RUNNER_OPTION", runner)];
    if is_true(&exported, AUTO_CAPTURE) {
        let mut args = vec!["auto", "--trigger", "session-end"];
        if !claude.is_empty() {
            args.extend(["--claude", &claude]);
        }
        let text = format!("{}\n", raw.trim_end_matches('\n'));
        detached::start(
            &exported,
            &install,
            Some("mem-capture"),
            &args,
            Some(&text),
            &extra,
        );
    }
    detached::start(
        &exported,
        &install,
        None,
        &tail_arguments(&exported, &claude),
        None,
        &extra,
    );
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{is_tail, tail_arguments};
    use mem_core::config::Env;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().copied())
    }

    #[test]
    fn the_tail_names_the_runs_that_follow() {
        let none = Env::default();
        assert_eq!(tail_arguments(&none, ""), ["hook", "session-end", "--tail"]);
        let all = env(&[
            ("MEM_STORE", "/s"),
            ("CLAUDE_PLUGIN_OPTION_AUTO_CURATION", "true"),
            ("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true"),
        ]);
        assert_eq!(
            tail_arguments(&all, "/bin/claude"),
            [
                "hook",
                "session-end",
                "--tail",
                "--claude",
                "/bin/claude",
                "--auto",
                "--settle"
            ]
        );
        let no_store = env(&[("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true")]);
        assert_eq!(
            tail_arguments(&no_store, ""),
            ["hook", "session-end", "--tail"]
        );
        let loose = env(&[
            ("MEM_STORE", "/s"),
            ("CLAUDE_PLUGIN_OPTION_AUTO_CURATION", "TRUE"),
        ]);
        assert_eq!(
            tail_arguments(&loose, ""),
            ["hook", "session-end", "--tail"]
        );
    }

    #[test]
    fn only_the_first_word_after_the_event_makes_a_tail() {
        assert!(is_tail(&["session-end", "--tail"]));
        assert!(is_tail(&["session-end", "--host", "claude", "--tail", "x"]));
        assert!(!is_tail(&["session-end"]));
        assert!(!is_tail(&["session-end", "x", "--tail"]));
    }
}
