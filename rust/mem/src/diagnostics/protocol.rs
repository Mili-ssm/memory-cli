//! Mirrors `memory_cli/commands/diagnostics.py` (`cmd_protocol`).
//!
//! `mem [--root R] protocol`, native: one JSON line with the version and the revisions of `core/protocol.py`
//! (`mem::protocol`), which the binary shares with its own `MEM_REQUIRE_PROTOCOL` check. The version is the crate's
//! (CI keeps it equal to `pyproject.toml`), where Python reads the installed package's metadata.
//!
//! Handed to `mem-py` for a sandboxed or clock-pinned session, a `MEM_REQUIRE_PROTOCOL` Python refuses, and every
//! shape but the exact words (an abbreviated `--he`, a stray word, `--`). `--help` comes from clap.

use crate::cli;
use clap::Command;
use mem::protocol::{HOOK_EVENTS, SERVED};
use mem_core::config::Env;
use mem_core::usage::{Json, dumps};
use std::ffi::OsString;

fn command() -> Command {
    Command::new("protocol")
        .bin_name("mem protocol")
        .about("print the memory-cli version and the protocols it speaks as JSON")
        .disable_version_flag(true)
}

/// What the words after `protocol` ask for.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Help,
    Print,
}

/// `None` for every shape argparse words itself.
fn parse(words: &[&str]) -> Option<Asked> {
    match words {
        [] => Some(Asked::Print),
        ["-h" | "--help"] => Some(Asked::Help),
        _ => None,
    }
}

/// `json.dumps` of the revisions, and the newline `print` adds.
fn output() -> String {
    let protocols = SERVED.iter().map(|n| Json::Int(i64::from(*n))).collect();
    let events = HOOK_EVENTS
        .iter()
        .map(|event| Json::Str((*event).to_owned()))
        .collect();
    dumps(&[
        ("version", Json::Str(mem_core::version().to_owned())),
        ("protocols", Json::List(protocols)),
        ("hook_events", Json::List(events)),
    ]) + "\n"
}

/// What `mem protocol WORDS...` asks, `None` when Python must answer it.
fn plan(rest: &[OsString], env: &Env) -> Option<Asked> {
    if cli::defers_for_sandbox_clock_or_refused_protocol(env) {
        return None;
    }
    parse(&cli::plain_words(rest)?)
}

/// Runs `mem protocol` and returns its exit code; `None` when Python must answer.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (_root, rest) = cli::split_args(args, &["protocol"])?;
    match plan(rest, &Env::from_process())? {
        Asked::Help => {
            let help = command().try_get_matches_from(["mem protocol", "--help"]);
            Some(help.err().map_or(0, |error| cli::print_help(&error)))
        }
        Asked::Print => Some(cli::emit(output().as_bytes(), b"").err().unwrap_or(0)),
    }
}

#[cfg(test)]
mod tests {
    use super::{Asked, output, parse, plan};
    use mem_core::config::Env;
    use std::ffi::OsString;

    #[test]
    fn only_the_exact_words_are_native() {
        assert_eq!(parse(&[]), Some(Asked::Print));
        assert_eq!(parse(&["-h"]), Some(Asked::Help));
        assert_eq!(parse(&["--help"]), Some(Asked::Help));
        for words in [vec!["--he"], vec!["x"], vec!["--"], vec!["-h", "-h"]] {
            assert_eq!(parse(&words), None, "{words:?}");
        }
    }

    #[test]
    fn the_line_is_what_json_dumps_prints() {
        assert_eq!(
            output(),
            format!(
                "{{\"version\": \"{}\", \"protocols\": [1, 2], \"hook_events\": [\"offload-policy\", \"post-compact\", \
                 \"pre-compact\", \"session-end\", \"session-env\", \"session-index\", \"session-start-sync\", \
                 \"subagent-start\"]}}\n",
                mem_core::version()
            )
        );
    }

    #[test]
    fn the_environment_decides_before_anything_is_printed() {
        let none: [OsString; 0] = [];
        assert_eq!(plan(&none, &Env::default()), Some(Asked::Print));
        for pairs in [
            vec![("MEM_SANDBOX", "1")],
            vec![("MEM_REQUIRE_PROTOCOL", "3")],
            vec![("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "tomorrow")],
        ] {
            assert_eq!(
                plan(&none, &Env::from_pairs(pairs.clone())),
                None,
                "{pairs:?}"
            );
        }
        assert_eq!(
            plan(&none, &Env::from_pairs([("MEM_REQUIRE_PROTOCOL", "2")])),
            Some(Asked::Print)
        );
    }
}
