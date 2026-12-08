//! Mirrors `memory_cli/commands/memory/settle.py` (`cmd_settle`), for `mem settle pending`.
//!
//! `mem settle pending [--json]` is native (`mem_core::session::settle_pending`), the first use included. Every
//! other `settle` subcommand, an `=` form, an abbreviation, `--help` and a parse error go to `mem-py` unchanged.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::Outcome;
use mem_core::session::settle_pending::{Request, settle_pending};
use std::ffi::OsString;

/// Whether `--json` was given; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<bool> {
    let words = cli::plain_words(rest)?;
    match words.as_slice() {
        ["pending"] => Some(false),
        ["pending", "--json"] => Some(true),
        _ => None,
    }
}

/// `time.time()` (negative before 1970): `cmd_settle` reads the wall clock itself, so the `MEM_TEST_NOW` pin does
/// not reach it.
fn wall_clock() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or_else(
            |before| -before.duration().as_secs_f64(),
            |d| d.as_secs_f64(),
        )
}

/// Runs `mem settle pending` and returns its exit code; `None` when the call is not one this binary answers.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["settle"])?;
    let json = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let today = config::today(&env);
    let request = Request {
        env: &env,
        store,
        today: &today,
        now: wall_clock(),
        json,
    };
    match settle_pending(&request) {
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

#[cfg(test)]
mod tests {
    use super::parse;
    use std::ffi::OsString;

    fn words(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_spellings_of_python_in_full_are_native() {
        assert_eq!(parse(&words(&["pending"])), Some(false));
        assert_eq!(parse(&words(&["pending", "--json"])), Some(true));
        for odd in [
            &["pending", "--js"][..],
            &["pending", "--json=1"],
            &["pending", "--json", "--json"],
            &["pending", "--help"],
            &["pend"],
            &["log"],
            &[],
        ] {
            assert_eq!(parse(&words(odd)), None, "{odd:?}");
        }
    }
}
