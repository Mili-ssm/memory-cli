//! Mirrors `memory_cli/commands/read.py` (`cmd_check`).
//!
//! `mem check`, native and read only. As `index.rs`: the binary prints only what the Python engine prints, and any
//! other call (a parse error, a store that does not exist or is read-only, a protocol-pinned session,
//! a store with a case `mem_core::notes::check` leaves to Python) returns `None` and goes to `mem-py` unchanged.
//!
//! The command line is `mem [--root ROOT] check [PATH...]`. `--help` goes to Python, which words it as argparse does.

use crate::cli::{self, Parsed};
use crate::cli::{Handled, OrDefer};
use clap::{Arg, Command};
use mem_core::config::{self, Env};
use mem_core::notes::{self, Stop};
use mem_core::platform::text_mode;
use std::ffi::OsString;

fn command() -> Command {
    Command::new("check")
        .bin_name("mem check")
        .about("validate the hub rules")
        .disable_version_flag(true)
        .arg(
            Arg::new("paths")
                .value_name("PATH")
                .num_args(0..)
                .help("print only problems in these notes or folders"),
        )
}

/// What `mem check WORDS...` asks: the paths to limit the problems to; `None` when Python must answer it first.
fn plan(rest: &[OsString]) -> Option<Vec<String>> {
    match cli::parse(command(), &cli::plain_words(rest)?) {
        // argparse words its own help
        Parsed::Help(_) | Parsed::Defer => None,
        Parsed::Matches(matches) => Some(
            matches
                .get_many::<String>("paths")
                .map(|paths| paths.cloned().collect())
                .unwrap_or_default(),
        ),
    }
}

/// Runs `mem check` and returns its exit code; `None` when the call is not one this binary handles by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["check"]).or_not_mine()?;
    let env = Env::from_process();
    let paths = plan(rest).or_unparsed(&["check"], rest)?;
    let root = match cli::store_folder_refusing(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    if !config::is_store(&root) {
        return cli::unported("a folder without the store marker");
    }
    match notes::check_scoped(&root, &paths) {
        Ok(problems) => {
            let out = problems.iter().fold(String::new(), |mut out, problem| {
                out.push_str(&problem.to_string());
                out.push('\n');
                out
            });
            Ok(cli::finish(
                out.as_bytes(),
                b"",
                i32::from(!problems.is_empty()),
            ))
        }
        Err(Stop::Message(message)) => {
            text_mode::write_stderr(&format!("mem: {message}\n"));
            Ok(2)
        }
        Err(Stop::Unsupported) => cli::unported("a store content the loaders do not support"),
    }
}

#[cfg(test)]
mod tests;
