//! Mirrors `memory_cli/commands/memory/settle.py` (`cmd_settle`).
//!
//! `mem settle log [--all]` and `mem settle due --minutes M` are native when `.settle-state.json` already exists
//! and is a valid state; `mem settle pending [--json]` is native, the first use included, and so is
//! `mem settle undo N` (`mem_core::session::settle`). So is `mem settle apply --verdicts F` for a file whose rows
//! are only `merge` or `nothing`: one with another row, or that Python reads differently, defers. Every other `settle` subcommand, an `=` form, an abbreviation,
//! `--help`, a value that starts with a dash and a parse error go to `mem-py` unchanged.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::Outcome;
use mem_core::py;
use mem_core::session::settle::{Request, Subcommand, settle};
use std::ffi::OsString;

/// The subcommand as the words ask for it; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Subcommand<'_>> {
    let words = cli::plain_words(rest)?;
    match words.as_slice() {
        ["log"] => Some(Subcommand::Log { all: false }),
        ["log", "--all"] => Some(Subcommand::Log { all: true }),
        ["pending"] => Some(Subcommand::Pending { json: false }),
        ["pending", "--json"] => Some(Subcommand::Pending { json: true }),
        ["due", "--minutes", minutes] if !minutes.starts_with('-') => Some(Subcommand::Due {
            minutes: py::float(minutes)?,
        }),
        ["apply", "--verdicts", path] if !path.starts_with('-') => {
            Some(Subcommand::Apply { verdicts: path })
        }
        ["undo", number] if number.bytes().all(|byte| byte.is_ascii_digit()) => {
            Some(Subcommand::Undo {
                number: number.parse().ok()?,
            })
        }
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

/// Runs `mem settle log`, `due`, `pending` or `undo` and returns its exit code; `None` when the call is not one this binary answers.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["settle"])?;
    let subcommand = parse(rest)?;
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
        subcommand,
    };
    match settle(&request) {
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
