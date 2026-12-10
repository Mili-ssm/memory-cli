//! Mirrors `memory_cli/commands/read.py` (`cmd_index`).
//!
//! `mem index`, native. As `find.rs`: the binary prints only what the Python engine prints, and any other call (a
//! parse error, a store that does not exist or is read-only, a sandboxed or protocol-pinned session, a topics file
//! Python words itself) returns `None` and goes to `mem-py` unchanged. Python takes no write lock for this command.
//!
//! The command line is `mem [--root ROOT] index`. `--help` comes from clap.

use crate::cli::{self, Parsed, Step};
use clap::Command;
use mem_core::config::{self, Env};
use mem_core::notes::{self, Stop};
use mem_core::platform::text_mode;
use std::ffi::OsString;

const STORE_MARKER: &str = "mem-store.yaml";

fn command() -> Command {
    Command::new("index")
        .bin_name("mem index")
        .about("regenerate the index blocks in the folder READMEs")
        .disable_version_flag(true)
}

/// What `mem index WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString], env: &Env) -> Option<Step<()>> {
    if cli::defers_for_sandbox_clock_or_protocol(env) {
        return None;
    }
    match cli::parse(command(), &cli::plain_words(rest)?) {
        Parsed::Help(error) => Some(Step::Help(error)),
        Parsed::Matches(_) => Some(Step::Run(())),
        Parsed::Defer => None,
    }
}

/// Runs `mem index` and returns its exit code; `None` when the call is not one this binary handles by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["index"])?;
    let env = Env::from_process();
    if let Step::Help(error) = plan(rest, &env)? {
        return Some(cli::print_help(&error));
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
            Some(cli::emit(out.as_bytes(), b"").err().unwrap_or(0))
        }
        Err(Stop::Message(message)) => {
            text_mode::write_stderr(&format!("mem: cannot build the index: {message}\n"));
            Some(1)
        }
        Err(Stop::Unsupported) => None,
    }
}

#[cfg(test)]
mod tests;
