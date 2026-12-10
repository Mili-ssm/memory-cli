//! `mem hook <event> [--host claude|codex]`, native for `offload-policy`, `session-env`, `session-index status`,
//! `session-index`, `subagent-start`, `session-start-sync`, `pre-compact` and `session-end` (not its `--tail`) on the Claude host (`session_index`,
//! `subagent_start`, `session_start_sync`, `pre_compact`, `session_end`), and `post-compact` on both (`post_compact`).
//!
//! The binary chooses native or Python from the argv and the environment alone, BEFORE it reads standard input: a call
//! it hands over goes whole to `mem-py` (`run` returns `None`), because once the payload is read it cannot be given
//! back. Handed over: every other event, an unknown or missing event, a bad `--host`, an argument that is not text,
//! a sandboxed or clock-pinned session, a `session-env` or `session-index` that its module hands over, and a `MEM_REQUIRE_PROTOCOL` that Python would refuse (`mem::protocol`).
//!
//! As `hooks/dispatch.py`, a hook never exits non-zero: 2 would block the action in Claude Code. The output is
//! written whole after the handler is done, as bytes with no newline translation.

mod detached;
mod input;
mod offload_policy;
mod payload;
mod post_compact;
mod pre_compact;
mod session_end;
mod session_env;
mod session_index;
mod session_start_sync;
mod status;
mod subagent_start;

use crate::cli;
use mem_core::config::Env;
use std::ffi::OsString;
use std::io::Write;
use std::time::Instant;

const HOSTS: [&str; 2] = ["claude", "codex"];

/// What the binary runs by itself.
#[derive(Debug, PartialEq, Eq)]
enum Native {
    OffloadPolicy { codex: bool },
    PostCompact,
    PreCompact,
    SessionEnd,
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

/// What `mem hook WORDS...` runs natively, `None` when Python must (see the module text). `words` follows `hook`.
fn plan(words: &[&str], env: &Env) -> Option<Native> {
    if cli::defers_for_sandbox_clock_or_refused_protocol(env) {
        return None;
    }
    let codex = codex_host(words, env)?;
    let event = words.first().filter(|word| !word.starts_with('-'))?;
    match *event {
        "offload-policy" => Some(Native::OffloadPolicy { codex }),
        // the Codex host takes its options from config files, which Python reads; the detached tail is Python's too
        "session-end"
            if !codex
                && env.get_exact("MEM_HOST") != Some("codex")
                && !session_end::is_tail(words) =>
        {
            Some(Native::SessionEnd)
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
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (hook, rest) = args.split_first()?;
    if hook != "hook"
        || std::env::vars_os()
            .any(|(name, value)| name.to_str().is_none() || value.to_str().is_none())
    {
        return None; // an environment that is not text: Python reads it as bytes, this port does not
    }
    let words: Vec<&str> = rest.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
    let started = Instant::now();
    let env = Env::from_process();
    let native = plan(&words, &env)?;
    let output = match native {
        Native::OffloadPolicy { codex } => offload_policy::output(&env, codex),
        Native::SessionEnd => {
            // never reads standard input before it knows: Python answers where the store or interpreter is unknown
            return session_end::run(&env).map(|()| 0);
        }
        Native::SessionEnv => {
            if session_env::needs_python(&env) {
                return None; // before the first write, and standard input is never read
            }
            session_env::run(&env);
            return Some(0);
        }
        Native::SessionIndex => {
            if session_index::needs_python(&env) {
                return None; // before standard input is read or anything is written
            }
            session_index::output(&env, started)
        }
        Native::SessionIndexStatus => {
            input::drain_stdin(input::DEADLINE);
            status::output(&env)
        }
        Native::SessionStartSync => {
            // never reads standard input; Python answers where the store or the interpreter is unknown
            return session_start_sync::run(&env).map(|()| 0);
        }
        Native::PostCompact => {
            if post_compact::needs_python_here() {
                return None; // before standard input is read
            }
            let raw = input::read_stdin(input::DEADLINE);
            match post_compact::output(&env, &raw) {
                Ok(output) => output,
                Err(post_compact::Forward) => return Some(subagent_start::forward(args, &raw)),
            }
        }
        Native::PreCompact => {
            if pre_compact::needs_python(&env) {
                return None; // before standard input is read
            }
            pre_compact::output(&env)
        }
        Native::SubagentStart => {
            if subagent_start::needs_python_here() {
                return None; // before standard input is read
            }
            let raw = input::read_stdin(input::DEADLINE);
            if subagent_start::may_recurse(&raw) {
                return Some(subagent_start::forward(args, &raw)); // the bytes are read: a child, never exec
            }
            subagent_start::output(&input::decode(&raw))
        }
    };
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(&output).and_then(|()| stdout.flush()); // a closed pipe changes no exit code
    Some(0)
}

#[cfg(test)]
mod tests {
    use super::{Native, plan, positional};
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
    fn session_end_is_native_but_for_its_tail() {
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
            assert_eq!(plan(words, &none), None, "the tail is Python's: {words:?}");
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
    fn the_environment_can_hand_the_call_to_python() {
        let words = ["offload-policy"];
        for pairs in [
            &[("MEM_REQUIRE_PROTOCOL", "2")][..],
            &[("MEM_REQUIRE_PROTOCOL", " 2")],
            &[("MEM_REQUIRE_PROTOCOL", "+2")],
            &[("MEM_REQUIRE_PROTOCOL", "02")],
            &[("MEM_REQUIRE_PROTOCOL", "0_2")],
            &[("MEM_REQUIRE_PROTOCOL", "")],
        ] {
            assert!(plan(&words, &env(pairs)).is_some(), "{pairs:?}");
        }
        for pairs in [
            &[("MEM_REQUIRE_PROTOCOL", "3")][..],
            &[("MEM_REQUIRE_PROTOCOL", "x")],
            &[("MEM_SANDBOX", "1")],
            &[("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "tomorrow")],
        ] {
            assert_eq!(plan(&words, &env(pairs)), None, "{pairs:?}");
            assert_eq!(plan(&["session-env"], &env(pairs)), None, "{pairs:?}");
        }
    }

    #[test]
    fn positional_drops_host_options_only() {
        assert_eq!(
            positional(&["e", "--host", "codex", "a", "--host=claude", "--x", "b"]),
            ["a", "--x", "b"]
        );
    }
}
