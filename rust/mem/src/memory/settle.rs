//! Mirrors `memory_cli/commands/memory/settle.py` (`cmd_settle`), for the two reads.
//!
//! `mem settle log [--all]` and `mem settle due --minutes M`, native when `.settle-state.json` already exists and
//! is a valid state (`mem_core::session::settle`). Every other `settle` subcommand, an `=` form, an abbreviation,
//! `--help`, a value that starts with a dash and a parse error go to `mem-py` unchanged.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::Outcome;
use mem_core::py;
use mem_core::session::settle::{Read, Request, settle_read};
use std::ffi::OsString;

/// The subcommand as the words ask for it; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Read> {
    let words = cli::plain_words(rest)?;
    match words.as_slice() {
        ["log"] => Some(Read::Log { all: false }),
        ["log", "--all"] => Some(Read::Log { all: true }),
        ["due", "--minutes", minutes] if !minutes.starts_with('-') => Some(Read::Due {
            minutes: py::float(minutes)?,
        }),
        _ => None,
    }
}

/// `time.time()` (negative before 1970): `cmd_settle` reads the wall clock itself, so the `MEM_TEST_NOW` pin does not reach it.
fn wall_clock() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or_else(
            |before| -before.duration().as_secs_f64(),
            |d| d.as_secs_f64(),
        )
}

/// Runs `mem settle log` or `due` and returns its exit code; `None` when the call is not one this binary answers.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["settle"])?;
    let read = parse(rest)?;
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
        read,
    };
    match settle_read(&request) {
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
mod tests;
