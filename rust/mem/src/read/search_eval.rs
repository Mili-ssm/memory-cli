//! Mirrors `memory_cli/commands/read.py` (`cmd_search_eval`).
//!
//! `mem search-eval [--min RECALL]`, native and read only: the recall and the mean reciprocal rank of the queries of
//! `docs/search-eval.md`. As `review.rs`: the binary prints only what the Python engine prints, and any other call
//! (`--help`, a parse error, a `--min` that is not a plain decimal, a store that does not
//! exist or has no marker, a protocol-pinned session, a table or a store `mem_core::notes::search_eval` leaves to
//! Python) returns `None` and goes to `mem-py` unchanged. Everything is gathered before anything is written.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::Env;
use mem_core::notes::{self, EVAL_FILE, Eval, Stop};
use mem_core::platform::text_mode;
use std::ffi::OsString;

/// What `mem search-eval` was asked: `--min`, when given.
#[derive(Debug, PartialEq)]
struct Request {
    min: Option<f64>,
}

/// The request of `mem search-eval WORDS...`; `None` for every shape argparse words
/// itself. The value is a plain decimal (`0.5`, `1`, `.5`, `-1`): `float()` also reads a `+`, exponents, `nan`, `inf`,
/// underscores and spaces, all left to Python.
fn plan(rest: &[OsString]) -> Option<Request> {
    match cli::plain_words(rest)?.as_slice() {
        [] => Some(Request { min: None }),
        ["--min", value] => {
            // `canonical` writes what `float()` reads in the spelling `parse` takes; a dash-led word argparse reads
            // as an option is no value
            if value.starts_with('-') && !cli::is_dash_value(&["search-eval"], value) {
                return None;
            }
            value.parse().ok().map(|min| Request { min: Some(min) })
        }
        _ => None,
    }
}

/// Runs `mem search-eval` and returns its exit code; `None` when the call is not one this binary handles by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["search-eval"]).or_not_mine()?;
    let env = Env::from_process();
    let request = plan(rest).or_unparsed(&["search-eval"], rest)?;
    if let Some(code) = cli::refuse_unreadable(&env, &[]) {
        return Ok(code);
    }
    let root = match cli::store_folder_refusing(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    match notes::search_eval(&root) {
        Ok(Eval::Missing) => Ok(cli::finish(
            b"",
            format!("mem: {EVAL_FILE} not found\n").as_bytes(),
            0,
        )),
        Ok(Eval::Measured(tally, warnings)) => {
            let report = tally.report(request.min);
            let stderr = warnings
                .iter()
                .map(|warning| format!("{warning}\n"))
                .chain([report.stderr])
                .collect::<String>();
            Ok(cli::finish(
                report.stdout.as_bytes(),
                stderr.as_bytes(),
                report.code,
            ))
        }
        Err(Stop::Message(message)) => {
            text_mode::write_stderr(&format!("mem: cannot evaluate search: {message}\n"));
            Ok(1)
        }
        Err(Stop::Unsupported) => {
            cli::unported("a table or a store content the loaders do not support")
        }
    }
}

#[cfg(test)]
mod tests;
