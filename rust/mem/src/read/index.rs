//! Mirrors `memory_cli/commands/read.py` (`cmd_index`).
//!
//! `mem index`, native. As `find.rs`: the binary prints only what the Python engine prints, and any other call (a
//! parse error, a store that does not exist or is read-only, a protocol-pinned session, a topics file
//! Python words itself) returns `None` and goes to `mem-py` unchanged. Python takes no write lock for this command.
//!
//! The command line is `mem [--root ROOT] index`. `--help` comes from clap.

use crate::cli::{self, Parsed, Step};
use crate::cli::{Handled, OrDefer};
use clap::Command;
use mem_core::config::{self, Env};
use mem_core::notes::{self, Stop};
use mem_core::platform::text_mode;
use std::ffi::OsString;

fn command() -> Command {
    Command::new("index")
        .bin_name("mem index")
        .about("regenerate the index blocks in the folder READMEs")
        .disable_version_flag(true)
}

/// What `mem index WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString]) -> Option<Step<()>> {
    match cli::parse(command(), &cli::plain_words(rest)?) {
        Parsed::Help(error) => Some(Step::Help(error)),
        Parsed::Matches(_) => Some(Step::Run(())),
        Parsed::Defer => None,
    }
}

/// Runs `mem index` and returns its exit code; `None` when the call is not one this binary handles by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["index"]).or_not_mine()?;
    let env = Env::from_process();
    if let Step::Help(error) = plan(rest).or_unparsed(&["index"], rest)? {
        return Ok(cli::print_help(&error));
    }
    let root = match cli::store_folder_refusing(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    if !config::is_store(&root) {
        return cli::unported("a folder without the store marker");
    }
    match notes::apply_index(&root) {
        Ok(changed) => {
            let out = changed.iter().fold(String::new(), |mut out, rel| {
                out.push_str("updated ");
                out.push_str(rel);
                out.push('\n');
                out
            });
            Ok(cli::finish(out.as_bytes(), b"", 0))
        }
        Err(Stop::Message(message)) => {
            text_mode::write_stderr(&format!("mem: cannot build the index: {message}\n"));
            Ok(1)
        }
        Err(Stop::Unsupported) => cli::unported("a store content the loaders do not support"),
    }
}

#[cfg(test)]
mod tests;
