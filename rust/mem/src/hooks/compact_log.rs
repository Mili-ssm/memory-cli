//! Mirrors `memory_cli/commands/hooks.py` (`cmd_compact_log`).
//!
//! `mem compact-log [--hook]`, native. Without `--hook` Python reads nothing and the check of an empty payload prints
//! nothing, so the call ends silent with 0 whatever the current folder is. With `--hook` the hook's JSON is read from
//! standard input to its end (no deadline, unlike `mem hook`), decoded as `sys.stdin` decodes it (`stdin::python_text`),
//! and checked as `mem hook post-compact` checks it (`post_compact`, one copy of the logic): the mismatch lines are
//! printed and the log line is appended. The command never fails.
//!
//! Handed over to `mem-py` before standard input is read: a non-text
//! environment, a store the port cannot resolve, a parse error or any option shape but the exact `--hook`,
//! a current folder that is gone, and a terminal on standard input. On Windows the input is UTF-8
//! (`input::windows_text`). After the read, bytes Python would decode differently and the inputs `post_compact` forwards go to `mem-py` as a child with the bytes on its stdin
//! (`main` does it with the kept input), before anything is written. Input that starts with a byte order mark is no
//! JSON to Python's `json.load` of the text stream, so it is silent (`mem hook` drops the mark).
//!
//! `--help` comes from clap.

use super::hook::{input, payload, post_compact};
use crate::cli::{Handled, OrDefer};
use crate::{cli, stdin};
use clap::{Arg, ArgAction, Command};
use mem_core::config::Env;
use mem_core::platform::WINDOWS;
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
fn plan(rest: &[OsString]) -> Option<Asked> {
    let words: Vec<&str> = rest.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
    parse(&words)
}

/// Runs `mem compact-log` and returns its exit code; `None` when Python must answer.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["compact-log"]).or_not_mine()?;
    let env = Env::from_process();
    let hook = match plan(rest).or_unparsed(&["compact-log"], rest)? {
        Asked::Help => return Ok(cli::help(command())),
        Asked::Check { hook } => hook,
    };
    // Python resolves the store first (`~user` is its to expand); the check itself never reads it
    cli::resolve_store(root_arg, &env)?;
    if !hook {
        return Ok(0);
    }
    if !cli::environment_is_text() {
        return cli::unported("an environment this port does not read"); // before standard input is read
    }
    let bytes = stdin::read_all().or_unported("a standard input this port cannot read")?;
    let text = if WINDOWS {
        input::windows_text(bytes)
    } else {
        stdin::python_text(bytes, &env)
    };
    let text = text.or_unported("standard input this port does not decode as Python does")?;
    if bytes.starts_with(BOM) {
        return Ok(0); // `json.load` refuses the BOM that `mem hook` drops: no input, nothing printed or logged
    }
    if payload::folder_is_gone(&text) {
        return Ok(0); // Python fails inside the check, silently: nothing printed or logged
    }
    let output = post_compact::output_for_text(&env, &text)
        .ok()
        .or_unported("a hook payload this port does not answer")?;
    Ok(cli::finish(&output, b"", 0))
}

#[cfg(test)]
mod tests {
    use super::{Asked, command, parse, plan};
    use clap::error::ErrorKind;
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
    fn the_hook_option_is_native() {
        let hook = [OsString::from("--hook")];
        assert!(plan(&hook).is_some());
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
