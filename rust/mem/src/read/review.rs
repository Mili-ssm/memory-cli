//! Mirrors `memory_cli/commands/read.py` (`cmd_review`).
//!
//! `mem review [--today DATE]`, native and read only: the requirements due for review, then the notes due for
//! re-testing, then those due for re-reading. As `check.rs`: the binary prints only what the Python engine prints,
//! and any other call (`--help`, a parse error, a `--today` that is not a real day, a store that does not exist or
//! is read-only, a protocol-pinned session) returns `None` and goes to `mem-py` unchanged.

use crate::cli::{self, Parsed};
use crate::cli::{Handled, OrDefer};
use clap::{Arg, Command};
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::notes;
use std::ffi::OsString;

fn command() -> Command {
    Command::new("review")
        .bin_name("mem review")
        .disable_version_flag(true)
        .arg(Arg::new("today").long("today").value_name("DATE"))
}

/// The day `mem review WORDS...` reads as today; `None` when Python must answer the call first.
fn plan(rest: &[OsString], env: &Env) -> Option<String> {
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
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["review"]).or_not_mine()?;
    let env = Env::from_process();
    let today = plan(rest, &env).or_unparsed(&["review"], rest)?;
    if let Some(code) = cli::refuse_unreadable(&env, &[]) {
        return Ok(code);
    }
    let root = match cli::store_folder_refusing(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    let lines = notes::review_lines(&root, &today);
    let unread: Vec<String> = ["topics.yaml", "docs/requirements.md"]
        .iter()
        .filter(|name| files::stat_raises(&root.join(name)))
        .map(|name| format!("mem: review: {name} cannot be read; what it lists is left out.\n"))
        .collect();
    let out = lines.iter().fold(String::new(), |mut out, line| {
        out.push_str(line);
        out.push('\n');
        out
    });
    Ok(cli::finish(out.as_bytes(), unread.concat().as_bytes(), 0))
}

#[cfg(test)]
mod tests;
