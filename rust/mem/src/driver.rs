//! The driver binaries (`mem-settle`, ...): each is a Rust entry that for now defers every argv to the Python entry of
//! the same name, `<python> -P -m memory_cli --bin NAME ARGS`, with `MEM_IMPL=python` so `memory_cli/__main__.py`
//! runs that entry itself and does not hand the start back to this binary (no loop). Python checks
//! `MEM_REQUIRE_PROTOCOL` and everything else, so the binary behaves exactly as the Python entry did.
//!
//! The interpreter is the one the sibling `mem-py` names (`installation::interpreter`, Unix), else the `python` that
//! sits beside this binary (a virtual environment's scripts folder, which is where Windows installs it).

use crate::{fallback, installation};
use mem_core::config::Env;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

const EXIT_FAILURE: i32 = 1;
const PYTHON: &str = if mem_core::platform::WINDOWS {
    "python.exe"
} else {
    "python"
};

/// The arguments after the interpreter: `-P -m memory_cli --bin NAME ARGS`.
fn python_args(entry: &str, args: &[OsString]) -> Vec<OsString> {
    ["-P", "-m", "memory_cli", "--bin", entry]
        .into_iter()
        .map(OsString::from)
        .chain(args.iter().cloned())
        .collect()
}

/// The interpreter of this installation: `mem-py`'s, else the `python` beside this binary.
fn interpreter(env: &Env) -> Option<PathBuf> {
    installation::interpreter(env).or_else(|| {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.join(PYTHON)).filter(|python| python.is_file())
    })
}

/// Ends the process like the Python entry `entry` would with `args`: the code to exit with (on Unix a start that
/// worked does not return).
#[must_use]
pub fn defer_to_python(entry: &str, args: &[OsString]) -> i32 {
    let Some(python) = interpreter(&Env::from_process()) else {
        eprintln!("{entry}: cannot find the Python of this installation");
        return EXIT_FAILURE;
    };
    let mut command = Command::new(python);
    command
        .args(python_args(entry, args))
        .env("MEM_IMPL", "python");
    fallback::run_command(command, None)
}

#[cfg(test)]
mod tests {
    use super::python_args;
    use std::ffi::OsString;

    #[test]
    fn the_python_entry_gets_the_whole_argv_after_its_name() {
        let args = [OsString::from("run"), OsString::from("--minutes=0")];
        let got = python_args("mem-settle", &args);
        assert_eq!(
            got,
            [
                "-P",
                "-m",
                "memory_cli",
                "--bin",
                "mem-settle",
                "run",
                "--minutes=0"
            ]
        );
        assert_eq!(python_args("mem-settle", &[]).len(), 5);
    }
}
