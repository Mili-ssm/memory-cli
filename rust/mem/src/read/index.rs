//! Mirrors `memory_cli/commands/read.py` (`cmd_index`).
//!
//! `mem index`, native. As `find.rs`: the binary prints only what the Python engine prints, and any other call (a
//! parse error, a store that does not exist or is read-only, a sandboxed or protocol-pinned session, a topics file
//! Python words itself) returns `None` and goes to `mem-py` unchanged. Python takes no write lock for this command.
//!
//! The command line is `mem [--root ROOT] index`. `--help` comes from clap.

use crate::cli::{self, BROKEN_PIPE};
use clap::{Command, error::ErrorKind};
use mem_core::config::{self, Env};
use mem_core::notes::{self, Stop};
use std::ffi::OsString;
use std::io::Write;

const STORE_MARKER: &str = "mem-store.yaml";

fn command() -> Command {
    Command::new("index")
        .bin_name("mem index")
        .about("regenerate the index blocks in the folder READMEs")
        .disable_version_flag(true)
}

/// Runs `mem index` and returns its exit code; `None` when the call is not one this binary handles by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["index"])?;
    let env = Env::from_process();
    if cli::deferred_to_python(&env) || rest.iter().any(|a| a.to_str().is_none()) {
        return None;
    }
    // clap reads a bare `--` as the end of options; argparse refuses it as an unrecognized argument
    if rest.iter().any(|a| a == "--") {
        return None;
    }
    let words = std::iter::once(OsString::from("mem index")).chain(rest.iter().cloned());
    match command().try_get_matches_from(words) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::DisplayHelp => {
            let _ = error.print();
            return Some(0);
        }
        // Any other parse error is argparse's to word and exit with: Python prints it
        Err(_) => return None,
    }
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !root.is_dir() || !root.join(STORE_MARKER).is_file() {
        return None;
    }
    match notes::apply_index(&root) {
        Ok(changed) => {
            let out = changed.iter().fold(String::new(), |mut out, rel| {
                out.push_str("updated ");
                out.push_str(rel);
                out.push('\n');
                out
            });
            let mut stdout = std::io::stdout().lock();
            if stdout
                .write_all(out.as_bytes())
                .and_then(|()| stdout.flush())
                .is_err()
            {
                return Some(BROKEN_PIPE);
            }
            Some(0)
        }
        Err(Stop::Message(message)) => {
            eprintln!("mem: cannot build the index: {message}");
            Some(1)
        }
        Err(Stop::Unsupported) => None,
    }
}

#[cfg(test)]
mod tests;
