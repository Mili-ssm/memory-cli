//! The `mem` command. No command is ported yet, so every argv runs the Python engine of the same installation.
//! The binary answers only what Python answers: the CLI surface does not change.
//!
//! `MEM_IMPL=python` forces the Python engine for every command, ported or not (the escape hatch, and the way the
//! parity tests compare the two). Once a command is ported, `ported` handles it before the fallback is tried.

mod fallback;

/// Runs a ported command and returns its exit code; `None` when the command is not ported. Nothing is ported yet.
fn ported(_args: &[std::ffi::OsString]) -> Option<i32> {
    None
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let forced_python = std::env::var_os("MEM_IMPL").is_some_and(|value| value == "python");
    if !forced_python && let Some(code) = ported(&args) {
        std::process::exit(code);
    }
    std::process::exit(fallback::run(&args));
}
