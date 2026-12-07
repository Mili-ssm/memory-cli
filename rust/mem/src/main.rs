//! The `mem` command. `mem confirm` / `mem observe` of a memory handle, `mem remember` in the project scope, `mem show` of notes, `mem find`, `mem index`, `mem search` and `mem session-index` (without `--hook`) and `mem hook offload-policy` / `session-index status` are native; every other argv runs the Python engine of the same installation.
//! The binary answers only what Python answers: the CLI surface does not change.
//!
//! `MEM_IMPL=python` forces the Python engine for every command, ported or not (the escape hatch, and the way the
//! parity tests compare the two). Once a command is ported, `ported` handles it before the fallback is tried.

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the binary is the one crate that talks to the terminal"
)]

use hooks::{hook, session_index};
use memory::{confirm, remember};
use read::{find, index, search, show};
use std::ffi::OsString;

mod cli;
mod fallback;
mod hooks;
mod memory;
mod parity;
mod read;

type Command = fn(&[OsString]) -> Option<i32>;

/// The native commands, tried in this order; each module documents what it answers and hands back the rest.
const COMMANDS: [Command; 8] = [
    hook::run,
    confirm::run,
    remember::run,
    show::run,
    find::run,
    index::run,
    search::run,
    session_index::run,
];

/// Runs a ported command and returns its exit code; `None` when the command is not ported. The hidden test-only
/// probes (`parity.rs`) take precedence over the native commands.
fn ported(args: &[OsString]) -> Option<i32> {
    parity::run(args).or_else(|| COMMANDS.iter().find_map(|command| command(args)))
}

/// Whether `MEM_IMPL` (its value, when set) forces the Python engine.
fn python_forced(impl_choice: Option<&std::ffi::OsStr>) -> bool {
    impl_choice.is_some_and(|value| value == "python")
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !python_forced(std::env::var_os("MEM_IMPL").as_deref())
        && let Some(code) = ported(&args)
    {
        std::process::exit(code);
    }
    std::process::exit(fallback::run(&args));
}

#[cfg(test)]
mod tests {
    use super::python_forced;
    use std::ffi::OsStr;

    #[test]
    fn only_the_value_python_forces_the_fallback() {
        assert!(python_forced(Some(OsStr::new("python"))));
        assert!(!python_forced(None));
        assert!(!python_forced(Some(OsStr::new("rust"))));
        assert!(!python_forced(Some(OsStr::new("python-process"))));
    }
}
