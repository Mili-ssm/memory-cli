//! Mirrors `memory_cli/commands/lifetimes.py` (`cmd_lifetimes`).
//!
//! `mem [--root R] lifetimes`, native: the lifetimes in force for the current project and for global memories, the
//! file each value comes from and the problems in the settings files. It only reads.
//!
//! Handed to `mem-py` before anything is printed: a sandboxed session, a bad clock pin, a refused
//! `MEM_REQUIRE_PROTOCOL`, an environment or a working folder that is not text or does not exist, a project or a
//! settings file Python words with an exception only it can name (`mem_core::memories::lifetimes_report`), and
//! every shape but the exact words (an abbreviated `--he`, a stray word, `--`). `--help` comes from clap.

use crate::cli;
use clap::Command;
use mem_core::config::{self, Env};
use mem_core::memories::{LifetimesCall, Outcome, lifetimes_report};
use std::ffi::OsString;

fn command() -> Command {
    Command::new("lifetimes")
        .bin_name("mem lifetimes")
        .about(
            "the lifetimes in force (days until a memory of each kind ends), where each value comes from, and the \
             problems in the settings files",
        )
        .disable_version_flag(true)
}

/// What the words after `lifetimes` ask for.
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

/// What `mem lifetimes WORDS...` asks, `None` when Python must answer it.
fn plan(rest: &[OsString], env: &Env) -> Option<Asked> {
    if cli::defers_for_sandbox_clock_or_refused_protocol(env) {
        return None;
    }
    parse(&cli::plain_words(rest)?)
}

/// Runs `mem lifetimes` and returns its exit code; `None` when Python must answer.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["lifetimes"])?;
    let env = Env::from_process();
    match plan(rest, &env)? {
        Asked::Help => {
            let help = command().try_get_matches_from(["mem lifetimes", "--help"]);
            Some(help.err().map_or(0, |error| cli::print_help(&error)))
        }
        Asked::Print => {
            if !cli::environment_is_text() {
                return None;
            }
            let store = config::resolve_store(root_arg, &env).ok()?;
            let cwd = std::env::current_dir().ok()?;
            let call = LifetimesCall {
                env: &env,
                cwd: &cwd,
                store: store.as_deref().filter(|folder| folder.is_dir()),
            };
            match lifetimes_report(&call) {
                Outcome::Defer(_) => None,
                Outcome::Done {
                    stdout,
                    stderr,
                    code,
                } => Some(
                    cli::emit(stdout.as_bytes(), stderr.as_bytes())
                        .err()
                        .unwrap_or(code),
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Asked, parse, plan};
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
    }
}
