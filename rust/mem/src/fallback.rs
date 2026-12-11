//! Runs the sibling `mem-py` launcher (the Python entry point of the same wheel) with the caller's argv.
//!
//! The launcher is found next to the *unresolved* `current_exe`: uv symlinks (Unix) or copies (Windows) every wheel
//! script into one bin folder, so `mem-py` sits beside `mem` there, and on Windows its trampoline embeds the
//! interpreter path, which survives the copy. No interpreter is searched. When it is absent (run from the
//! environment's own scripts folder through a link), the folder of the resolved executable is tried.
//!
//! Without input already read, Unix replaces this process (`exec`), so signals, exit status, PID and stdin are those
//! of `mem-py` itself. Windows has no `exec`: the binary waits for the child and ends with its exit code, ignoring
//! Ctrl+C and Ctrl+Break so the child, which shares the console, is the one that decides.
//!
//! A command that read standard input before it deferred (`stdin.rs`) cannot be replaced by `exec`: `mem-py` runs as
//! a child with the bytes on its stdin, the same argv and environment and the same stdout and stderr, and this process
//! ends with its exit code (a child killed by a signal makes this process die by the same signal, `platform::relay`; `128 + signal` only if that fails). A mid-stream read error of standard input forwards nothing that was read so far (`stdin.rs`).

use mem_core::memories::Deferral;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const EXIT_FAILURE: i32 = 1;
const LAUNCHER: &str = if mem_core::platform::WINDOWS {
    "mem-py.exe"
} else {
    "mem-py"
};

/// The `mem-py` launcher beside this binary.
#[must_use]
pub fn launcher() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let resolved = exe.canonicalize().ok();
    [Some(exe), resolved]
        .into_iter()
        .flatten()
        .filter_map(|path| Some(path.parent()?.join(LAUNCHER)))
        .find(|path| path.is_file())
}

/// The line that tells why a call was handed over; printed only when the launcher is missing, so a hand-over that
/// works stays silent.
#[must_use]
pub fn handover_line(why: &Deferral) -> String {
    let reason = if why.why.is_empty() {
        String::new()
    } else {
        format!(": {}", why.why)
    };
    format!("mem: hand-over ({}){reason}", why.kind.word())
}

/// Runs the engine with `args`, feeding it `input` (what this process already read from standard input) when there
/// is some. `why` is the reason of the hand-over, told only when the engine cannot be found. Returns the code to
/// end with: the engine's, or a failure when it cannot be started; on Unix without `input` it returns only on
/// failure.
#[must_use]
pub fn run(args: &[OsString], input: Option<&[u8]>, why: &Deferral) -> i32 {
    let Some(launcher) = launcher() else {
        eprintln!("mem: the Python launcher `{LAUNCHER}` is not next to this binary");
        eprintln!("{}", handover_line(why));
        return EXIT_FAILURE;
    };
    launch(&launcher, args, input)
}

fn launch(launcher: &Path, args: &[OsString], input: Option<&[u8]>) -> i32 {
    let mut command = Command::new(launcher);
    command.args(args);
    run_command("mem", command, input)
}

/// Runs `command` the way `run` runs the launcher (`exec` on Unix when no input was read, else a relayed child), for
/// a caller that sets its own program, arguments and environment (the drivers); `who` is the program named in the
/// error when the command cannot start.
#[must_use]
pub fn run_command(who: &str, mut command: Command, input: Option<&[u8]>) -> i32 {
    let started = match input {
        Some(bytes) => start_with_input(&mut command, bytes),
        None => start(&mut command),
    };
    match started {
        Ok(code) => code,
        Err(err) => {
            eprintln!(
                "{who}: cannot start {}: {err}",
                Path::new(command.get_program()).display()
            );
            EXIT_FAILURE
        }
    }
}

/// Spawns the child with `input` on its stdin and waits. The write runs in a thread, so a body larger than the pipe
/// does not stall the child, which may answer before it has read everything (a closed pipe is no error then).
fn start_with_input(command: &mut Command, input: &[u8]) -> std::io::Result<i32> {
    command.stdin(Stdio::piped());
    let (mut child, _relay) = spawn_child(command)?;
    let pipe = child.stdin.take();
    let code = std::thread::scope(|scope| {
        scope.spawn(move || {
            if let Some(mut pipe) = pipe {
                let _ = pipe.write_all(input); // the child may exit without reading it
            }
        });
        child.wait()
    })?;
    Ok(exit_code(code))
}

#[cfg(unix)]
fn spawn_child(
    command: &mut Command,
) -> std::io::Result<(std::process::Child, mem_core::platform::relay::Relay)> {
    mem_core::platform::relay::spawn_relayed(command)
}

#[cfg(windows)]
fn spawn_child(command: &mut Command) -> std::io::Result<(std::process::Child, ())> {
    ignore_interrupts();
    Ok((command.spawn()?, ()))
}

#[cfg(unix)]
fn exit_code(status: std::process::ExitStatus) -> i32 {
    mem_core::platform::relay::end_like(status).unwrap_or(EXIT_FAILURE)
}

#[cfg(windows)]
fn exit_code(status: std::process::ExitStatus) -> i32 {
    status.code().unwrap_or(EXIT_FAILURE)
}

#[cfg(unix)]
fn start(command: &mut Command) -> std::io::Result<i32> {
    use std::os::unix::process::CommandExt;
    Err(command.exec()) // returns only when the process could not be replaced
}

#[cfg(windows)]
fn start(command: &mut Command) -> std::io::Result<i32> {
    ignore_interrupts();
    // The exit code is a `u32` on Windows; an `i32` keeps the bit pattern `process::exit` passes on.
    Ok(exit_code(command.status()?))
}

#[cfg(windows)]
fn ignore_interrupts() {
    // SAFETY: plain FFI call with a null handler and `TRUE`, which only turns Ctrl+C handling off for this process.
    // The child (Python) installs its own handler.
    #[expect(unsafe_code, reason = "FFI call into the Windows console API")]
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1)
    };
}

#[cfg(all(test, unix))]
mod tests {
    use super::{handover_line, launch};
    use mem_core::memories::{Deferral, Kind};
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// Writing a script while another test forks makes its `exec` fail with "text file busy": one test at a time.
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A `mem-py` stand-in: `script` runs with the call's words as its arguments.
    fn fake(folder: &Path, script: &str) -> std::path::PathBuf {
        let path = folder.join("mem-py");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn words(items: &[&std::path::Path]) -> Vec<OsString> {
        items.iter().map(|p| p.as_os_str().to_owned()).collect()
    }

    #[test]
    fn the_handover_line_names_the_kind_and_the_reason_when_there_is_one() {
        let line = |kind, why: &'static str| handover_line(&Deferral::new(kind, why));
        assert_eq!(
            line(Kind::Unported, "a flag"),
            "mem: hand-over (unported): a flag"
        );
        assert_eq!(
            line(Kind::ByteExact, "a message"),
            "mem: hand-over (byte-exact): a message"
        );
        assert_eq!(
            line(Kind::Unclassified, "x"),
            "mem: hand-over (unclassified): x"
        );
        assert_eq!(
            handover_line(&Deferral::bare()),
            "mem: hand-over (unclassified)"
        );
    }

    #[test]
    fn the_child_gets_the_argv_and_every_byte_of_the_input() {
        let _one = serial();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let child = fake(dir.path(), "cat > \"$1\"; exit 7");
        let input: Vec<u8> = (0..=255u8).cycle().take(3 << 20).collect(); // far beyond a pipe's buffer
        let code = launch(&child, &words(&[&out]), Some(&input));
        assert_eq!(code, 7);
        assert_eq!(std::fs::read(&out).unwrap(), input);
    }

    #[test]
    fn a_child_that_ignores_its_input_does_not_stall_the_parent() {
        let _one = serial();
        let dir = tempfile::tempdir().unwrap();
        let child = fake(dir.path(), "exit 3");
        let input = vec![b'x'; 4 << 20];
        assert_eq!(launch(&child, &[], Some(&input)), 3);
    }

    #[test]
    fn an_empty_input_is_an_empty_stdin_not_the_parents() {
        let _one = serial();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        let child = fake(dir.path(), "cat > \"$1\"");
        assert_eq!(launch(&child, &words(&[&out]), Some(b"")), 0);
        assert_eq!(std::fs::read(&out).unwrap(), b"");
    }

    #[test]
    fn a_launcher_that_cannot_start_is_a_failure() {
        let _one = serial();
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(launch(&dir.path().join("absent"), &[], Some(b"x")), 1);
    }
}
