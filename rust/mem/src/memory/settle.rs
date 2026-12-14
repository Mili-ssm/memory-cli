//! Mirrors `memory_cli/commands/memory/settle.py` (`cmd_settle`).
//!
//! `mem settle log [--all]`, `due --minutes M`, `pending [--json]` and `undo N` (`N`: `-1` and `+1` too, up to 128
//! bits; a word of letters is argparse's refusal, byte-exact) are native, the first use of the settle state included (`mem_core::session::settle`). So is `mem settle apply --verdicts F` for a file whose rows
//! are only `merge` or `nothing`: one with another row, or that Python reads differently, defers. Every other `settle`
//! subcommand, an `=` form, an abbreviation, `--help`, a value that starts with a dash and a parse error go to
//! `mem-py` unchanged.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::Deferral;
use mem_core::platform::sandbox;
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
        ["due", "--minutes", minutes]
            if !minutes.starts_with('-') || cli::is_dash_value(&["settle", "due"], minutes) =>
        {
            Some(Subcommand::Due {
                minutes: py::float(minutes)?,
            })
        }
        ["apply", "--verdicts", path] if !path.starts_with('-') => {
            Some(Subcommand::Apply { verdicts: path })
        }
        ["undo", number] => Some(Subcommand::Undo {
            number: whole_number(number)?,
        }),
        _ => None,
    }
}

/// `int(word)` for the forms argparse hands to `int` as one positional: an optional sign and ASCII digits (`-1` is a
/// negative number, which argparse reads as a value; `+1` is a word). `None` for any other form and for a number
/// wider than 128 bits.
fn whole_number(word: &str) -> Option<i128> {
    let digits = word.strip_prefix(['+', '-']).unwrap_or(word);
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| word.parse().ok())?
}

/// `settle undo WORD` where `int(WORD)` cannot succeed (a word of letters): argparse refuses it and words the error.
fn refused_number(rest: &[OsString]) -> Result<(), Deferral> {
    match rest {
        [undo, word]
            if undo == "undo"
                && word
                    .to_str()
                    .is_some_and(|word| word.bytes().all(|byte| byte.is_ascii_alphabetic())) =>
        {
            cli::byte_exact(cli::BAD_VALUE)
        }
        _ => Ok(()),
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
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["settle"]).or_not_mine()?;
    refused_number(rest)?;
    let subcommand = parse(rest).or_unparsed(&["settle"], rest)?;
    let env = Env::from_process();
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let today = config::today(&env);
    let request = Request {
        env: &env,
        store,
        today: &today,
        sandboxed: sandbox::active(&env),
        now: wall_clock(),
        subcommand,
    };
    cli::answer(settle(&request))
}

#[cfg(test)]
mod tests;
