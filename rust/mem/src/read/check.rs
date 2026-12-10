//! Mirrors `memory_cli/commands/read.py` (`cmd_check`).
//!
//! `mem check`, native and read only. As `index.rs`: the binary prints only what the Python engine prints, and any
//! other call (a parse error, a store that does not exist or is read-only, a sandboxed or protocol-pinned session,
//! a store with a case `mem_core::notes::check` leaves to Python) returns `None` and goes to `mem-py` unchanged.
//!
//! The command line is `mem [--root ROOT] check [PATH...]`. `--help` goes to Python, which words it as argparse does.

use crate::cli::{self, Parsed};
use clap::{Arg, Command};
use mem_core::config::{self, Env};
use mem_core::notes::{self, Stop};
use mem_core::platform::text_mode;
use std::ffi::OsString;

const STORE_MARKER: &str = "mem-store.yaml";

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
fn plan(rest: &[OsString], env: &Env) -> Option<Vec<String>> {
    if cli::defers_for_sandbox_clock_or_protocol(env) {
        return None;
    }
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
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["check"])?;
    let env = Env::from_process();
    let paths = plan(rest, &env)?;
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !root.is_dir() || !root.join(STORE_MARKER).is_file() {
        return None;
    }
    match notes::check_scoped(&root, &paths) {
        Ok(problems) => {
            let out = problems.iter().fold(String::new(), |mut out, problem| {
                out.push_str(&problem.to_string());
                out.push('\n');
                out
            });
            let sent = cli::emit(out.as_bytes(), b"");
            Some(
                sent.err()
                    .unwrap_or_else(|| i32::from(!problems.is_empty())),
            )
        }
        Err(Stop::Message(message)) => {
            text_mode::write_stderr(&format!("mem: {message}\n"));
            Some(2)
        }
        Err(Stop::Unsupported) => None,
    }
}

#[cfg(test)]
mod tests;
