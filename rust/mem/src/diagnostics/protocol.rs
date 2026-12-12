//! Mirrors `memory_cli/commands/diagnostics.py` (`cmd_protocol`).
//!
//! `mem [--root R] protocol`, native: one JSON line with the version and the revisions of `core/protocol.py`
//! (`mem::protocol`), which the binary shares with its own `MEM_REQUIRE_PROTOCOL` check. The version is the crate's
//! (CI keeps it equal to `pyproject.toml`), where Python reads the installed package's metadata.
//!
//! Handed to `mem-py` for a clock-pinned session, a `MEM_REQUIRE_PROTOCOL` Python refuses, and every
//! shape but the exact words (an abbreviated `--he`, a stray word, `--`). `--help` comes from clap.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use clap::Command;
use mem::protocol::{HOOK_EVENTS, SERVED};
use mem_core::usage::{Json, dumps};
use std::ffi::OsString;

fn command() -> Command {
    Command::new("protocol")
        .bin_name("mem protocol")
        .about("print the memory-cli version and the protocols it speaks as JSON")
        .disable_version_flag(true)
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
fn plan(rest: &[OsString]) -> Option<cli::Bare> {
    cli::bare(&cli::plain_words(rest)?)
}

/// Runs `mem protocol` and returns its exit code; `None` when Python must answer.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (_root, rest) = cli::split_args(args, &["protocol"]).or_not_mine()?;
    match plan(rest).or_unparsed(&["protocol"], rest)? {
        cli::Bare::Help => Ok(cli::help(command())),
        cli::Bare::Print => Ok(cli::finish(output().as_bytes(), b"", 0)),
    }
}

#[cfg(test)]
mod tests {
    use super::{output, plan};
    use crate::cli;
    use std::ffi::OsString;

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
    fn a_bare_call_prints() {
        let none: [OsString; 0] = [];
        assert_eq!(plan(&none), Some(cli::Bare::Print));
    }
}
