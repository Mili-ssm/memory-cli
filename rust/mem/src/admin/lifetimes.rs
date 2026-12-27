//! Mirrors `memory_cli/commands/lifetimes.py` (`cmd_lifetimes`).
//!
//! `mem [--root R] lifetimes`, native: the lifetimes in force for the current project and for global memories, the
//! file each value comes from and the problems in the settings files. It only reads.
//!
//! Handed to `mem-py` before anything is printed: an environment or a working folder that is not text or does not exist, a project or a
//! settings file Python words with an exception only it can name (`mem_core::memories::lifetimes_report`), and
//! every shape but the exact words (an abbreviated `--he`, a stray word, `--`). `--help` comes from clap.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use clap::Command;
use mem_core::config::Env;
use mem_core::memories::{LifetimesCall, lifetimes_report};
use mem_core::platform::sandbox;
use std::ffi::OsString;

fn command() -> Command {
    Command::new("lifetimes")
        .bin_name("mem lifetimes")
        .about(
            "the lifetimes in force (days until a memory of each kind ends), where each value comes from, and the \
             problems in the settings files",
        )
        .disable_version_flag(true)
}

/// What `mem lifetimes WORDS...` asks, `None` when Python must answer it.
fn plan(rest: &[OsString]) -> Option<cli::Bare> {
    cli::bare(&cli::plain_words(rest)?)
}

/// Runs `mem lifetimes` and returns its exit code; `None` when Python must answer.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["lifetimes"]).or_not_mine()?;
    let env = Env::from_process();
    match plan(rest).or_unparsed(&["lifetimes"], rest)? {
        cli::Bare::Help => Ok(cli::help(command())),
        cli::Bare::Print => {
            if let Some(code) = cli::refuse_unreadable(&env, &[]) {
                return Ok(code);
            }
            let store = cli::resolve_store(root_arg, &env)?;
            // a deleted working folder is in no project
            let cwd = cli::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
            let call = LifetimesCall {
                env: &env,
                sandboxed: sandbox::active(&env),
                cwd: &cwd,
                store: store.as_deref().filter(|folder| folder.is_dir()),
            };
            cli::answer(lifetimes_report(&call))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::plan;
    use crate::cli;
    use std::ffi::OsString;

    #[test]
    fn a_bare_call_prints() {
        let none: [OsString; 0] = [];
        assert_eq!(plan(&none), Some(cli::Bare::Print));
    }
}
