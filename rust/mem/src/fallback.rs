//! Runs the sibling `mem-py` launcher (the Python entry point of the same wheel) with the caller's argv.
//!
//! The launcher is found next to the *unresolved* `current_exe`: uv symlinks (Unix) or copies (Windows) every wheel
//! script into one bin folder, so `mem-py` sits beside `mem` there, and on Windows its trampoline embeds the
//! interpreter path, which survives the copy. No interpreter is searched. When it is absent (run from the
//! environment's own scripts folder through a link), the folder of the resolved executable is tried.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

const EXIT_FAILURE: i32 = 1;
const LAUNCHER: &str = if cfg!(windows) {
    "mem-py.exe"
} else {
    "mem-py"
};

fn launcher() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let resolved = exe.canonicalize().ok();
    [Some(exe), resolved]
        .into_iter()
        .flatten()
        .filter_map(|path| Some(path.parent()?.join(LAUNCHER)))
        .find(|path| path.is_file())
}

/// The exit code to end with: the engine's own (Windows codes exceed 255, so it is an `i32`).
pub fn run(args: &[OsString]) -> i32 {
    let Some(launcher) = launcher() else {
        eprintln!("mem: the Python launcher `{LAUNCHER}` is not next to this binary");
        return EXIT_FAILURE;
    };
    // stdio and the environment are inherited. A signal kill has no exit code: report failure.
    match Command::new(&launcher).args(args).status() {
        Ok(status) => status.code().unwrap_or(EXIT_FAILURE),
        Err(err) => {
            eprintln!("mem: cannot start {}: {err}", launcher.display());
            EXIT_FAILURE
        }
    }
}
