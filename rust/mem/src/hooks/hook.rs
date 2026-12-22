//! `mem hook <event> [--host claude|codex]`, native for `offload-policy`, `session-env`, `session-index status`,
//! `session-index`, `subagent-start`, `session-start-sync`, `pre-compact` and `session-end` (its `--tail` included) on the Claude host (`session_index`,
//! `subagent_start`, `session_start_sync`, `pre_compact`, `session_end`), and `post-compact` on both (`post_compact`).
//!
//! A bad `--host` and an unknown or missing event are Python's usage refusals, answered here (`refusal`).
//!
//! The binary chooses native or Python from the argv and the environment, mostly BEFORE it reads standard input: a call
//! handed over then (`run` returns a deferral) goes whole to `mem-py`, which reads standard input itself. Handed over
//! there: a known event this port leaves (the Codex host forms), an event word that is not text
//! (other words are only compared), an `offload-policy` whose environment holds a variable it reads (`READS`) that is not
//! text, any other event whose environment holds a variable that is not text, and a `session-env` or `session-index`
//! that its module hands over. A hand-over decided AFTER the read (`hand_over`) keeps
//! the bytes read with `stdin::keep`, and `main` gives them to `mem-py` on its standard input with the
//! original argv.
//!
//! As `hooks/dispatch.py`, a hook never exits non-zero: 2 would block the action in Claude Code. The output is
//! written whole after the handler is done, as bytes with no newline translation.

mod detached;
mod input;
mod offload_policy;
pub(in crate::hooks) mod payload;
pub(in crate::hooks) mod post_compact;
mod pre_compact;
mod session_end;
mod session_env;
pub(in crate::hooks) mod session_index;
mod session_start_sync;
mod status;
mod subagent_start;

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::Env;
use mem_core::platform::{WINDOWS, text_mode};
use mem_core::py::repr;
use std::ffi::OsString;
use std::io::Write;
use std::time::Instant;

const HOSTS: [&str; 2] = ["claude", "codex"];
/// The events `hooks/registry.py` has a handler for, native or not.
const EVENTS: [&str; 8] = [
    "offload-policy",
    "post-compact",
    "pre-compact",
    "session-end",
    "session-env",
    "session-index",
    "session-start-sync",
    "subagent-start",
];

/// What the binary runs by itself.
#[derive(Debug, PartialEq, Eq)]
enum Native {
    OffloadPolicy { codex: bool },
    PostCompact,
    PreCompact,
    SessionEnd,
    SessionEndTail,
    SessionEnv,
    SessionIndex,
    SessionIndexStatus,
    SessionStartSync,
    SubagentStart,
}

/// The `--host` value (`--host V` or `--host=V`), else `MEM_HOST`, else claude; `None` for a bad `--host`.
/// `Some(true)` is codex.
fn codex_host(words: &[&str], env: &Env) -> Option<bool> {
    for (index, word) in words.iter().enumerate() {
        let value = if *word == "--host" {
            words.get(index + 1).copied().unwrap_or("")
        } else if let Some(joined) = word.strip_prefix("--host=") {
            joined
        } else {
            continue;
        };
        return HOSTS.contains(&value).then_some(value == "codex");
    }
    Some(env.get_exact("MEM_HOST") == Some("codex"))
}

/// The words after the event without `--host V` / `--host=V`.
fn positional<'a>(words: &[&'a str]) -> Vec<&'a str> {
    let mut rest = Vec::new();
    let mut skip = false;
    for word in &words[1..] {
        if skip {
            skip = false;
        } else if *word == "--host" {
            skip = true;
        } else if !word.starts_with("--host=") {
            rest.push(*word);
        }
    }
    rest
}

/// The text of `dispatch.run`'s two usage refusals (printed as `memory: hook: <text>`, exit 0), `None` when the call
/// names a known event and a good `--host`. The event is empty when missing or an option, as in Python.
fn refusal(words: &[&str], env: &Env) -> Option<String> {
    if codex_host(words, env).is_none() {
        return Some("--host takes claude or codex".to_owned());
    }
    let event = words.first().filter(|word| !word.starts_with('-')).copied();
    let event = event.unwrap_or("");
    (!EVENTS.contains(&event)).then(|| format!("unknown event {}", repr(event)))
}

/// What `mem hook WORDS...` runs natively, `None` when Python must (see the module text). `words` follows `hook`.
fn plan(words: &[&str], env: &Env) -> Option<Native> {
    let codex = codex_host(words, env)?;
    let event = words.first().filter(|word| !word.starts_with('-'))?;
    match *event {
        "offload-policy" => Some(Native::OffloadPolicy { codex }),
        // the Codex host takes its options from config files, which Python reads
        "session-end" if !codex && env.get_exact("MEM_HOST") != Some("codex") => {
            Some(if session_end::is_tail(words) {
                Native::SessionEndTail
            } else {
                Native::SessionEnd
            })
        }
        "session-env" if !session_env::settles(env) => Some(Native::SessionEnv),
        "session-index" if positional(words).first() == Some(&"status") => {
            Some(Native::SessionIndexStatus)
        }
        // the Codex host takes its options from config files, which Python reads
        "session-index" if !codex && env.get_exact("MEM_HOST") != Some("codex") => {
            Some(Native::SessionIndex)
        }
        // the Codex host takes its options (the store included) from config files, which Python reads
        "session-start-sync" if !codex && env.get_exact("MEM_HOST") != Some("codex") => {
            Some(Native::SessionStartSync)
        }
        // the check reads nothing of the host's options
        "post-compact" => Some(Native::PostCompact),
        "pre-compact" if !codex && env.get_exact("MEM_HOST") != Some("codex") => {
            Some(Native::PreCompact)
        }
        // the Codex host may name the plugin launcher as the command, which Python resolves
        "subagent-start" if !codex => Some(Native::SubagentStart),
        _ => None,
    }
}

/// Runs `mem hook` natively and returns its exit code (always 0); `None` when Python must run it.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (hook, rest) = args.split_first().or_not_mine()?;
    if hook != "hook" {
        return cli::not_mine();
    }
    // Python names the event in a refusal, so it must be text; the other words are only compared
    if rest.first().is_some_and(|event| event.to_str().is_none()) {
        return cli::unported("a hook event that is not text");
    }
    let owned: Vec<String> = rest
        .iter()
        .map(|w| w.to_string_lossy().into_owned())
        .collect();
    let words: Vec<&str> = owned.iter().map(String::as_str).collect();
    let started = Instant::now();
    let env = Env::from_process();
    if let Some(message) = refusal(&words, &env) {
        text_mode::write_stderr(&format!("memory: hook: {message}\n")); // a hook never fails the host: exit 0
        return Ok(0);
    }
    let native = plan(&words, &env).or_unported(cli::UNPARSED)?;
    // an environment that is not text: Python reads it as bytes; only what the handler reads matters for a pure one
    let unreadable = match native {
        Native::OffloadPolicy { .. } => offload_policy::needs_python(&env),
        _ => !cli::environment_is_text(),
    };
    if unreadable {
        return cli::unported("an environment that is not text");
    }
    let output = match native {
        Native::OffloadPolicy { codex } => offload_policy::output(&env, codex),
        Native::SessionEnd => {
            // never reads standard input before it knows: Python answers where the store or the program is unknown
            return session_end::run(&env).map_or_else(cli::unported, |()| Ok(0));
        }
        Native::SessionEndTail => {
            session_end::run_tail(&env, &words); // reads no standard input, prints nothing
            return Ok(0);
        }
        Native::SessionEnv => {
            if std::env::current_dir().is_err() {
                gone_folder("session-env");
                return Ok(0);
            }
            if session_env::needs_python(&env) {
                return cli::unported("a hook state this port leaves to Python"); // before the first write, and standard input is never read
            }
            session_env::run(&env);
            return Ok(0);
        }
        Native::SessionIndex => {
            if session_index::needs_python(&env) {
                return cli::unported("a hook state this port leaves to Python"); // before standard input is read or anything is written
            }
            session_index::output(&env, started)
        }
        Native::SessionIndexStatus => {
            input::drain_stdin(input::DEADLINE);
            status::output(&env)
        }
        Native::SessionStartSync => {
            // never reads standard input; Python answers where the store or the program is unknown
            return session_start_sync::run(&env).map_or_else(cli::unported, |()| Ok(0));
        }
        Native::PostCompact => {
            if WINDOWS {
                return cli::unported("a hook state this port leaves to Python"); // before standard input is read
            }
            let raw = input::read_stdin(input::DEADLINE);
            if payload::folder_is_gone(&payload::decode(&raw)) {
                gone_folder("post-compact");
                return Ok(0);
            }
            match post_compact::output(&env, &raw) {
                Ok(output) => output,
                Err(post_compact::Forward) => return hand_over(raw),
            }
        }
        Native::PreCompact => {
            if pre_compact::needs_python(&env) {
                return cli::unported("a hook state this port leaves to Python"); // before standard input is read
            }
            pre_compact::output(&env)
        }
        Native::SubagentStart => {
            if subagent_start::needs_python_here() {
                return cli::unported("a hook state this port leaves to Python"); // before standard input is read
            }
            let raw = input::read_stdin(input::DEADLINE);
            if payload::folder_is_gone(&payload::decode(&raw)) {
                gone_folder("subagent-start");
                return Ok(0);
            }
            subagent_start::output(&input::decode(&raw))
        }
    };
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(&output).and_then(|()| stdout.flush()); // a closed pipe changes no exit code
    Ok(0)
}

/// A hook that needs the current folder and finds it gone: Python fails inside the hook with a raw `FileNotFoundError`;
/// here the same answer (a line on stderr, exit 0 as every hook, nothing written) names the cause.
pub(super) fn gone_folder(event: &str) {
    text_mode::write_stderr(&format!(
        "memory: hook: {event}: the current folder no longer exists, so nothing was done\n"
    ));
}

/// The payload is read, so Python takes it from `main` as a child with the bytes on its stdin, and with the argv as
/// the user wrote it, never the canonical one (`main` owns that line).
fn hand_over(raw: Vec<u8>) -> Handled {
    crate::stdin::keep(raw);
    cli::unported("a hook payload this port does not answer")
}

#[cfg(test)]
mod tests {
    use super::{Native, plan, positional, refusal};
    use mem_core::config::Env;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().copied())
    }

    #[test]
    fn the_native_events_and_nothing_else() {
        let none = Env::default();
        assert_eq!(
            plan(&["offload-policy"], &none),
            Some(Native::OffloadPolicy { codex: false })
        );
        assert_eq!(
            plan(&["offload-policy", "--host", "codex"], &none),
            Some(Native::OffloadPolicy { codex: true })
        );
        assert_eq!(
            plan(
                &["offload-policy", "--host=claude", "x"],
                &env(&[("MEM_HOST", "codex")])
            ),
            Some(Native::OffloadPolicy { codex: false })
        );
        assert_eq!(
            plan(&["offload-policy"], &env(&[("MEM_HOST", "codex")])),
            Some(Native::OffloadPolicy { codex: true })
        );
        assert_eq!(
            plan(
                &["session-index", "--host", "codex", "status", "more"],
                &none
            ),
            Some(Native::SessionIndexStatus)
        );
        assert_eq!(plan(&["session-env", "x"], &none), Some(Native::SessionEnv));
        assert_eq!(
            plan(&["subagent-start", "--host=claude"], &none),
            Some(Native::SubagentStart)
        );
        assert_eq!(
            plan(&["session-start-sync", "--host=claude", "x"], &none),
            Some(Native::SessionStartSync)
        );
        assert_eq!(plan(&["pre-compact"], &none), Some(Native::PreCompact));
        for event in ["session-start-sync", "pre-compact", "session-end"] {
            assert_eq!(plan(&[event, "--host", "codex"], &none), None, "{event}");
            assert_eq!(
                plan(&[event], &env(&[("MEM_HOST", "codex")])),
                None,
                "{event}"
            );
        }

        assert_eq!(plan(&["subagent-start", "--host", "codex"], &none), None);
        assert_eq!(
            plan(&["subagent-start"], &env(&[("MEM_HOST", "codex")])),
            None
        );
        for words in [&["session-index"][..], &["session-index", "full", "x"]] {
            assert_eq!(plan(words, &none), Some(Native::SessionIndex), "{words:?}");
        }
        assert_eq!(
            plan(&["session-index"], &env(&[("MEM_HOST", "codex")])),
            None,
            "the Codex host reads its options from config files"
        );
        assert_eq!(
            plan(
                &["session-index", "--host", "claude"],
                &env(&[("MEM_HOST", "codex")])
            ),
            None
        );
        assert_eq!(
            plan(
                &["session-env"],
                &env(&[("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "false")])
            ),
            Some(Native::SessionEnv)
        );
        assert_eq!(
            plan(
                &["session-env"],
                &env(&[("CLAUDE_PLUGIN_OPTION_AUTO_SETTLE", "true")])
            ),
            None
        );
        for words in [
            &[][..],
            &["--host", "codex"],
            &["session-index", "--host", "status"],
            &["session-index", "--host", "codex"],
            &["session-index", "--host=codex", "full"],
            &["no-such-event"],
            &["offload-policy", "--host"],
            &["offload-policy", "--host", "Codex"],
            &["session-env", "--host", "Codex"],
            &["offload-policy", "--host="],
            &["session-index", "status", "--host", "x"],
        ] {
            assert_eq!(plan(words, &none), None, "{words:?}");
        }
    }

    #[test]
    fn a_bad_host_or_event_is_refused_with_pythons_text_and_the_host_first() {
        let none = Env::default();
        let host = Some("--host takes claude or codex".to_owned());
        let unknown = |event: &str| Some(format!("unknown event {event}"));
        for (words, expected) in [
            (&["offload-policy", "--host", "x"][..], host.clone()),
            (&["no-such-event", "--host="], host),
            (&["it's"], unknown("\"it's\"")),
            (&[], unknown("''")),
            (&["--host", "codex"], unknown("''")),
            (&["pre-compact", "--host", "codex"], None),
            (&["session-end", "--tail"], None),
        ] {
            assert_eq!(refusal(words, &none), expected, "{words:?}");
        }
    }

    #[test]
    fn session_end_and_its_tail_are_native() {
        let none = Env::default();
        assert_eq!(plan(&["session-end"], &none), Some(Native::SessionEnd));
        assert_eq!(
            plan(&["session-end", "--host=claude", "x"], &none),
            Some(Native::SessionEnd)
        );
        for words in [
            &["session-end", "--tail"][..],
            &["session-end", "--host=claude", "--tail", "--auto"],
        ] {
            assert_eq!(
                plan(words, &none),
                Some(Native::SessionEndTail),
                "{words:?}"
            );
        }
    }

    #[test]
    fn post_compact_is_native_on_both_hosts() {
        let none = Env::default();
        for words in [&["post-compact"][..], &["post-compact", "--host", "codex"]] {
            assert_eq!(plan(words, &none), Some(Native::PostCompact), "{words:?}");
        }
        assert_eq!(
            plan(&["post-compact"], &env(&[("MEM_HOST", "codex")])),
            Some(Native::PostCompact)
        );
    }

    #[test]
    fn a_sandboxed_session_runs_the_same_events() {
        let sandboxed = env(&[("MEM_SANDBOX", "1")]);
        assert_eq!(
            plan(&["offload-policy"], &sandboxed),
            Some(Native::OffloadPolicy { codex: false })
        );
        assert_eq!(plan(&["session-env"], &sandboxed), Some(Native::SessionEnv));
        assert_eq!(
            plan(&["session-index"], &sandboxed),
            Some(Native::SessionIndex)
        );
    }

    #[test]
    fn positional_drops_host_options_only() {
        assert_eq!(
            positional(&["e", "--host", "codex", "a", "--host=claude", "--x", "b"]),
            ["a", "--x", "b"]
        );
    }
}
