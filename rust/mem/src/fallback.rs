//! Runs the sibling `mem-py` launcher (the Python entry point of the same wheel) with the caller's argv.
//!
//! The launcher is found next to the *unresolved* `current_exe`: uv symlinks (Unix) or copies (Windows) every wheel
//! script into one bin folder, so `mem-py` sits beside `mem` there, and on Windows its trampoline embeds the
//! interpreter path, which survives the copy. No interpreter is searched. When it is absent (run from the
//! environment's own scripts folder through a link), the folder of the resolved executable is tried.
//!
//! Unix replaces this process (`exec`), so signals, exit status, PID and stdin are those of `mem-py` itself. Windows
//! has no `exec`: the binary waits for the child and ends with its exit code, ignoring Ctrl+C and Ctrl+Break so the
//! child, which shares the console, is the one that decides.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;

const EXIT_FAILURE: i32 = 1;
const LAUNCHER: &str = if mem_core::platform::WINDOWS {
    "mem-py.exe"
} else {
    "mem-py"
};

/// The `mem-py` launcher beside this binary.
pub(crate) fn launcher() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let resolved = exe.canonicalize().ok();
    [Some(exe), resolved]
        .into_iter()
        .flatten()
        .filter_map(|path| Some(path.parent()?.join(LAUNCHER)))
        .find(|path| path.is_file())
}

/// Ends the process with the engine's exit code; returns only on failure, with the code to end with.
pub(crate) fn run(args: &[OsString]) -> i32 {
    let Some(launcher) = launcher() else {
        eprintln!("mem: the Python launcher `{LAUNCHER}` is not next to this binary");
        return EXIT_FAILURE;
    };
    let mut command = Command::new(&launcher);
    command.args(args);
    match start(&mut command) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("mem: cannot start {}: {err}", launcher.display());
            EXIT_FAILURE
        }
    }
}

#[cfg(unix)]
fn start(command: &mut Command) -> std::io::Result<i32> {
    use std::os::unix::process::CommandExt;
    Err(command.exec()) // returns only when the process could not be replaced
}

#[cfg(windows)]
fn start(command: &mut Command) -> std::io::Result<i32> {
    // SAFETY: plain FFI call with a null handler and `TRUE`, which only turns Ctrl+C handling off for this process.
    // The child (Python) installs its own handler.
    #[expect(unsafe_code, reason = "FFI call into the Windows console API")]
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1)
    };
    // The exit code is a `u32` on Windows; an `i32` keeps the bit pattern `process::exit` passes on.
    Ok(command.status()?.code().unwrap_or(EXIT_FAILURE))
}
