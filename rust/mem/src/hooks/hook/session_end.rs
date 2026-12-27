//! `mem hook session-end`: the port of `hooks/session_end.py`. Silent, always exit 0. In order, as
//! Python: the store env (`session_start_sync::exported`), the input (read to its end or 2 s), then with the option
//! `auto_capture` exactly `true` `mem-capture auto --trigger session-end [--claude PATH]` detached with the input on
//! its standard input, then ONE detached `mem hook session-end --tail [--claude PATH] [--auto] [--settle]` with its
//! input closed (`tail`: the commit, then `mem-auto` and `mem-settle` started together).
//!
//! Where no program to start is known, that start is logged and skipped.

mod tail;

use super::detached;
use super::input;
use super::paths;
use super::session_start_sync::{NO_PROGRAM, exported};
use mem_core::config::Env;
use mem_core::platform::executables::find_claude;

const AUTO_CAPTURE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE";
const AUTO_CURATION: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION";
const AUTO_SETTLE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE";
const RUNNER: &str = "CLAUDE_PLUGIN_OPTION_RUNNER";
const TAIL: &str = "--tail";

/// Whether the call is the detached tail (`words` follows the event).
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

/// Runs the handler; an error is why Python must (nothing was read, started or written).
pub(super) fn run(env: &Env) -> Result<(), &'static str> {
    let exported = match exported(env) {
        Ok(exported) => exported,
        Err(variable) => {
            paths::say_no_store("session-end", variable);
            return Ok(());
        }
    };
    let capture =
        is_true(&exported, AUTO_CAPTURE).then(|| detached::target(&exported, Some("mem-capture")));
    if matches!(capture, Some(None)) {
        super::skipped("session-end", NO_PROGRAM); // the capture only: the tail still runs
    }
    let tail = detached::target(&exported, None).ok_or(NO_PROGRAM)?;
    let raw = input::decode(&input::read_stdin(input::DEADLINE));
    let claude = find_claude(exported.vars());
    let runner = exported.get_exact(RUNNER).unwrap_or_default();
    let extra = [("MEM_RUNNER_OPTION", runner)];
    if let Some(Some(capture)) = capture {
        let mut args = vec!["auto", "--trigger", "session-end"];
        if !claude.is_empty() {
            args.extend(["--claude", &claude]);
        }
        let text = format!("{}\n", raw.trim_end_matches('\n'));
        detached::start(&exported, &capture, &args, Some(&text), &extra);
    }
    detached::start(
        &exported,
        &tail,
        &tail_arguments(&exported, &claude),
        None,
        &extra,
    );
    Ok(())
}

/// Runs `mem hook session-end --tail`; `words` follows the event.
pub(super) fn run_tail(env: &Env, words: &[&str]) {
    let positional = super::positional(words);
    tail::run(env, positional.get(1..).unwrap_or_default());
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
