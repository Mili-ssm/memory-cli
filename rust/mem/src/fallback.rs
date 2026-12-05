//! Runs `python -P -m memory_cli <argv>` with the interpreter of the installation this binary belongs to.
//!
//! The wheel installs `mem` into the environment's scripts folder, next to `python`. uv links the tool's `mem` into
//! `~/.local/bin` on Unix (a symlink) and copies it on Windows, so the lookup resolves symlinks of `current_exe`
//! (macOS does not) and expects `python` beside the real file.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

const EXIT_FAILURE: i32 = 1;

fn interpreter() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let dir = exe.parent().ok_or(std::io::ErrorKind::NotFound)?;
    let name = if cfg!(windows) {
        "python.exe"
    } else {
        "python"
    };
    Ok(dir.join(name))
}

/// The exit code to end with: the engine's own (Windows codes exceed 255, so it is an `i32`).
pub fn run(args: &[OsString]) -> i32 {
    let python = match interpreter() {
        Ok(python) if python.is_file() => python,
        Ok(python) => {
            eprintln!("mem: no Python found at {}", python.display());
            return EXIT_FAILURE;
        }
        Err(err) => {
            eprintln!("mem: cannot locate this installation: {err}");
            return EXIT_FAILURE;
        }
    };
    // stdio and the environment are inherited. A signal kill has no exit code: report failure.
    match Command::new(&python)
        .args(["-P", "-m", "memory_cli"])
        .args(args)
        .status()
    {
        Ok(status) => status.code().unwrap_or(EXIT_FAILURE),
        Err(err) => {
            eprintln!("mem: cannot start {}: {err}", python.display());
            EXIT_FAILURE
        }
    }
}
