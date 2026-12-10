//! Mirrors `memory_cli/commands/hooks.py` (`cmd_compact_log`).
//!
//! `mem compact-log [--hook]`, native. Without `--hook` Python reads nothing and the check of an empty payload prints
//! nothing, so the call ends silent with 0 whatever the current folder is. With `--hook` the hook's JSON is read from
//! standard input to its end (no deadline, unlike `mem hook`), decoded as `sys.stdin` decodes it (`stdin::python_text`),
//! and checked as `mem hook post-compact` checks it (`post_compact`, one copy of the logic): the mismatch lines are
//! printed and the log line is appended. The command never fails.
//!
//! Handed over to `mem-py` before standard input is read: a sandboxed, clock-pinned or protocol-refused session, a
//! non-text environment, a store the port cannot resolve, a parse error or any option shape but the exact `--hook`,
//! Windows, a current folder that is gone, and a terminal on standard input. After the read, bytes Python would decode
//! differently and the inputs `post_compact` forwards go to `mem-py` as a child with the bytes on its stdin
//! (`main` does it with the kept input), before anything is written. Input that starts with a byte order mark is no
//! JSON to Python's `json.load` of the text stream, so it is silent (`mem hook` drops the mark).
//!
//! `--help` comes from clap.

use super::hook::{environment_is_text, post_compact};
use crate::{cli, stdin};
use clap::{Arg, ArgAction, Command};
use mem_core::config::{self, Env};
use std::ffi::OsString;

/// The UTF-8 byte order mark.
const BOM: &[u8] = b"\xef\xbb\xbf";

fn command() -> Command {
    Command::new("compact-log")
        .bin_name("mem compact-log")
        .about("check the handoff block of a compaction summary and log counts")
        .disable_version_flag(true)
        .arg(
            Arg::new("hook")
                .long("hook")
                .action(ArgAction::SetTrue)
                .help("read the hook's JSON from standard input"),
        )
}

/// What the words after `compact-log` ask for.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Help,
    Check { hook: bool },
}

/// `None` for every shape argparse words itself: an abbreviated or repeated option, stray words, `--`.
fn parse(words: &[&str]) -> Option<Asked> {
    match words {
        ["-h" | "--help"] => Some(Asked::Help),
        [] => Some(Asked::Check { hook: false }),
        ["--hook"] => Some(Asked::Check { hook: true }),
        _ => None,
    }
}

/// What `mem compact-log WORDS...` asks, `None` when Python must answer it before anything is read.
fn plan(rest: &[OsString], env: &Env) -> Option<Asked> {
    if cli::defers_for_sandbox_clock_or_refused_protocol(env) {
        return None;
    }
    let words: Vec<&str> = rest.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
    parse(&words)
}

/// Runs `mem compact-log` and returns its exit code; `None` when Python must answer.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["compact-log"])?;
    let env = Env::from_process();
    let hook = match plan(rest, &env)? {
        Asked::Help => {
            let help = command().try_get_matches_from(["mem compact-log", "--help"]);
            return Some(help.err().map_or(0, |error| cli::print_help(&error)));
        }
        Asked::Check { hook } => hook,
    };
    // Python resolves the store first (`~user` is its to expand); the check itself never reads it
    config::resolve_store(root_arg, &env).ok()?;
    if !hook {
        return Some(0);
    }
    if !environment_is_text() || post_compact::needs_python_here() {
        return None; // before standard input is read
    }
    let bytes = stdin::read_all()?;
    let text = stdin::python_text(bytes, &env)?;
    if bytes.starts_with(BOM) {
        return Some(0); // `json.load` refuses the BOM that `mem hook` drops: no input, nothing printed or logged
    }
    let output = post_compact::output_for_text(&env, &text).ok()?;
    Some(cli::emit(&output, b"").err().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::{Asked, command, parse, plan};
    use clap::error::ErrorKind;
    use mem_core::config::Env;
    use std::ffi::OsString;

    #[test]
    fn only_the_exact_spellings_are_native() {
        assert_eq!(parse(&[]), Some(Asked::Check { hook: false }));
        assert_eq!(parse(&["--hook"]), Some(Asked::Check { hook: true }));
        assert_eq!(parse(&["-h"]), Some(Asked::Help));
        assert_eq!(parse(&["--help"]), Some(Asked::Help));
        for words in [
            vec!["--ho"],
            vec!["--h"],
            vec!["--hook=1"],
            vec!["--hook", "--hook"],
            vec!["--hook", "-h"],
            vec!["--"],
            vec!["extra"],
            vec!["--bogus"],
        ] {
            assert_eq!(parse(&words), None, "{words:?}");
        }
    }

    #[test]
    fn the_environment_decides_before_anything_is_read() {
        let hook = [OsString::from("--hook")];
        assert!(plan(&hook, &Env::default()).is_some());
        for pairs in [
            [("MEM_SANDBOX", "1")],
            [("MEM_REQUIRE_PROTOCOL", "3")],
            [("MEM_REQUIRE_PROTOCOL", "x")],
        ] {
            assert_eq!(plan(&hook, &Env::from_pairs(pairs)), None, "{pairs:?}");
        }
        let served = Env::from_pairs([("MEM_REQUIRE_PROTOCOL", "2")]);
        assert!(plan(&hook, &served).is_some());
    }

    #[test]
    fn help_names_the_hook_option() {
        let error = command()
            .try_get_matches_from(["mem compact-log", "--help"])
            .expect_err("help is an error value");
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        assert!(error.to_string().contains("--hook"));
    }
}
