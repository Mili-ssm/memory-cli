//! Mirrors `memory_cli/commands/hooks.py` (`cmd_session_index`).
//!
//! `mem session-index`, native for the plain call: `[--root ROOT] session-index [--list N]` prints the text that
//! opens a session (`mem-core/session/index.rs`). As `search.rs`, the binary prints only what the Python engine prints
//! and any other call returns `None` and goes to `mem-py` unchanged.
//!
//! The project's entry in the registry and the day's due-count cache (when it is missing or stale) are written here,
//! after every line is gathered, as Python writes them first and prints after.
//!
//! Left to Python, by design: `--hook` (the hook's input, log and plugin-root record: Task 11), `MEM_HOST=codex` with no
//! `mem` launcher on PATH (Python then names the absolute command), a protocol-pinned session, a parse
//! error, an abbreviated option, a `--list` that is not a plain integer, and whatever `mem-core` returns `Unsupported` for, which names its own reason in the
//! hand-over (Python would print what the port does not reproduce, or rewrite a due-count cache holding floats or
//! numbers serde cannot read). Every line is gathered before any is written, so a call that
//! turns out to need Python has printed nothing.
//!
//! `--help` comes from clap.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use clap::{Arg, ArgAction, Command};
use mem_core::config::Env;
use mem_core::memories::locations::register;
use mem_core::memories::{Deferral, Kind};
use mem_core::session::{Index, Started, session_start};
use std::ffi::OsString;

fn command() -> Command {
    Command::new("session-index")
        .bin_name("mem session-index")
        .about("print the text that opens a session: usage rules and counts")
        .disable_version_flag(true)
        .arg(
            Arg::new("hook")
                .long("hook")
                .action(ArgAction::SetTrue)
                .help("read the hook's JSON from standard input (its cwd locates the project) and log the call"),
        )
        .arg(
            Arg::new("list")
                .long("list")
                .value_name("N")
                .help("also list up to N of the project's newest memories"),
        )
}

/// A `--list` value as argparse's `int()` takes it, in the plain form only (an optional sign and ASCII digits); `None`
/// for anything else, which Python judges (spaces, underscores, other scripts' digits, a number past the machine's range).
fn limit_of(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// What the words after `session-index` ask for.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Help,
    List(i64),
}

/// `None` for every shape argparse words itself: an option that is not exactly spelled, `--hook`, a value that is not a
/// plain integer, stray words, `--`.
fn parse(words: &[&str]) -> Option<Asked> {
    if matches!(words, ["-h" | "--help"]) {
        return Some(Asked::Help);
    }
    let mut limit = 0;
    let mut rest = words.iter();
    while let Some(word) = rest.next() {
        let value = match *word {
            "--list" => rest.next()?,
            joined if joined.starts_with("--list=") => &joined["--list=".len()..],
            _ => return None,
        };
        limit = limit_of(value)?;
    }
    Some(Asked::List(limit))
}

/// What `mem session-index WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString]) -> Option<Asked> {
    let words: Vec<&str> = rest.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
    parse(&words)
}

/// Runs `mem session-index` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["session-index"]).or_not_mine()?;
    let env = Env::from_process();
    let limit = match plan(rest).or_unparsed(&["session-index"], rest)? {
        Asked::Help => return Ok(cli::help(command())),
        Asked::List(limit) => limit,
    };
    let store = cli::resolve_store(root_arg, &env)?;
    let cwd = cli::current_dir()?;
    let Started {
        text,
        registry,
        due_cache,
        ..
    } = session_start(&Index {
        cwd: &cwd,
        env: &env,
        store: store.as_deref(),
        limit,
        writes_registry: true,
    })
    .map_err(|why| Deferral::new(Kind::Unported, why.0))?;
    if let Some(planned) = registry {
        // Python's `register_project` swallows a failed write: the text is printed all the same
        let _ = register::write(&planned);
    }
    if let Some(cache) = due_cache {
        cache.write();
    }
    Ok(cli::finish(format!("{text}\n").as_bytes(), b"", 0))
}

#[cfg(test)]
mod tests {
    use super::{Asked, command, limit_of, parse, plan};
    use clap::error::ErrorKind;
    use std::ffi::OsString;

    #[test]
    fn the_words_decide_before_any_store_is_read() {
        let os = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(plan(&os(&["--list", "2"])), Some(Asked::List(2)));
        assert_eq!(plan(&os(&["--hook"])), None);
    }

    #[test]
    fn a_list_is_a_plain_integer_and_the_last_one_wins() {
        assert_eq!(parse(&[]), Some(Asked::List(0)));
        assert_eq!(parse(&["--list", "3"]), Some(Asked::List(3)));
        assert_eq!(parse(&["--list=50"]), Some(Asked::List(50)));
        assert_eq!(parse(&["--list", "-1"]), Some(Asked::List(-1)));
        assert_eq!(parse(&["--list", "1", "--list=2"]), Some(Asked::List(2)));
        assert_eq!(parse(&["-h"]), Some(Asked::Help));
        assert_eq!(parse(&["--help"]), Some(Asked::Help));
    }

    #[test]
    fn what_argparse_words_itself_is_left_to_python() {
        for words in [
            vec!["--hook"],
            vec!["--list"],
            vec!["--list", "x"],
            vec!["--list", "1_0"],
            vec!["--list", " 3"],
            vec!["--list", ""],
            vec!["--list", "99999999999999999999"],
            vec!["--lis", "3"],
            vec!["--l", "3"],
            vec!["--"],
            vec!["extra"],
            vec!["--help", "--list", "2"],
            vec!["--list", "2", "-h"],
        ] {
            assert_eq!(parse(&words), None, "{words:?}");
        }
        assert_eq!(limit_of("+7"), Some(7));
        assert_eq!(limit_of("-"), None);
    }

    #[test]
    fn help_names_both_options() {
        let error = command()
            .try_get_matches_from(["mem session-index", "--help"])
            .expect_err("help is an error value");
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        let text = error.to_string();
        assert!(text.contains("--hook") && text.contains("--list <N>"));
    }
}
