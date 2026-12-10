//! Mirrors `memory_cli/commands/read.py` (`cmd_review`).
//!
//! `mem review [--today DATE]`, native and read only: the requirements due for review, then the notes due for
//! re-testing, then those due for re-reading. As `check.rs`: the binary prints only what the Python engine prints,
//! and any other call (`--help`, a parse error, a `--today` that is not a real day, a store that does not exist or
//! is read-only, a sandboxed or protocol-pinned session, a store with a case `mem_core::notes::review_lines` leaves
//! to Python) returns `None` and goes to `mem-py` unchanged.

use crate::cli::{self, Parsed};
use clap::{Arg, Command};
use mem_core::config::{self, Env};
use mem_core::notes;
use std::ffi::OsString;

const STORE_MARKER: &str = "mem-store.yaml";

fn command() -> Command {
    Command::new("review")
        .bin_name("mem review")
        .disable_version_flag(true)
        .arg(Arg::new("today").long("today").value_name("DATE"))
}

/// The day `mem review WORDS...` reads as today; `None` when Python must answer the call first.
fn plan(rest: &[OsString], env: &Env) -> Option<String> {
    if cli::defers_for_sandbox_clock_or_protocol(env) || !cli::environment_is_text() {
        return None;
    }
    match cli::parse(command(), &cli::plain_words(rest)?) {
        // argparse words its own help and its own refusal of a date
        Parsed::Help(_) | Parsed::Defer => None,
        Parsed::Matches(matches) => match matches.get_one::<String>("today") {
            Some(day) => config::is_day(day).then(|| day.clone()),
            None => Some(config::today(env)),
        },
    }
}

/// Runs `mem review` and returns its exit code; `None` when the call is not one this binary handles by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["review"])?;
    let env = Env::from_process();
    let today = plan(rest, &env)?;
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !root.is_dir() || !root.join(STORE_MARKER).is_file() {
        return None;
    }
    let lines = notes::review_lines(&root, &today)?;
    let out = lines.iter().fold(String::new(), |mut out, line| {
        out.push_str(line);
        out.push('\n');
        out
    });
    Some(cli::emit(out.as_bytes(), b"").err().unwrap_or(0))
}

#[cfg(test)]
mod tests;
