//! Mirrors `memory_cli/commands/lifetimes.py` (`cmd_lifetimes`).
//!
//! `mem [--root R] lifetimes`, native: the lifetimes in force for the current project and for global memories, the
//! file each value comes from and the problems in the settings files. It only reads.
//!
//! Handed to `mem-py` before anything is printed: a sandboxed session, an environment or a working folder that is not text or does not exist, a project or a
//! settings file Python words with an exception only it can name (`mem_core::memories::lifetimes_report`), and
//! every shape but the exact words (an abbreviated `--he`, a stray word, `--`). `--help` comes from clap.

use crate::cli;
use clap::Command;
use mem_core::config::{self, Env};
use mem_core::memories::{LifetimesCall, lifetimes_report};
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
fn plan(rest: &[OsString], env: &Env) -> Option<cli::Bare> {
    // sandbox narrows the read scope (G2b)
    if cli::defers_for_sandbox(env) {
        return None;
    }
    cli::bare(&cli::plain_words(rest)?)
}

/// Runs `mem lifetimes` and returns its exit code; `None` when Python must answer.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["lifetimes"])?;
    let env = Env::from_process();
    match plan(rest, &env)? {
        cli::Bare::Help => Some(cli::help(command())),
        cli::Bare::Print => {
            if !cli::environment_is_text() {
                return None;
            }
            let store = config::resolve_store(root_arg, &env).ok()?;
            let cwd = std::env::current_dir().ok()?;
            let call = LifetimesCall {
                env: &env,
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
    use mem_core::config::Env;
    use std::ffi::OsString;

    #[test]
    fn the_environment_decides_before_anything_is_printed() {
        let none: [OsString; 0] = [];
        assert_eq!(plan(&none, &Env::default()), Some(cli::Bare::Print));
        assert_eq!(plan(&none, &Env::from_pairs([("MEM_SANDBOX", "1")])), None);
    }
}
