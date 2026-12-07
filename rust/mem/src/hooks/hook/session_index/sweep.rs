//! The detached `mem-capture sweep` (`start_sweep` of `hooks/session_index.py`, `detached.start`): it captures the
//! sessions of this folder left open and never ended, with the hook's input on its standard input.
//!
//! Python starts `<python> -P -m memory_cli --bin mem-capture sweep [--claude PATH]`. The binary runs the same with
//! the interpreter of its sibling `mem-py` launcher (its shebang), and a call that needs it where none is found goes
//! to Python before standard input is read. `PYTHONPATH` is not set: the interpreter of an installed launcher finds
//! `memory_cli` itself (Python adds its package folder for a run from source).

use mem_core::config::Env;
use mem_core::platform::executables::find_claude;
use mem_core::platform::processes::spawn_detached;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The interpreter named by the first line of `launcher`: `#!<path>` and nothing else on the line. POSIX only.
fn shebang(launcher: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(launcher).ok()?;
    let first = bytes.split(|b| *b == b'\n').next()?;
    let line = std::str::from_utf8(first).ok()?.trim_end_matches('\r');
    let path = line.strip_prefix("#!")?.trim();
    let interpreter = PathBuf::from(path);
    let plain =
        !path.is_empty() && !path.contains(char::is_whitespace) && interpreter.is_absolute();
    (plain && interpreter.is_file()).then_some(interpreter)
}

/// The Python that runs the engine of this installation, `None` when the binary cannot learn it.
pub(super) fn interpreter() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    shebang(&crate::fallback::launcher()?)
}

/// The arguments after the interpreter: `-P -m memory_cli --bin mem-capture sweep [--claude PATH]`.
fn arguments(claude: &str) -> Vec<&str> {
    let mut args = vec!["-P", "-m", "memory_cli", "--bin", "mem-capture", "sweep"];
    if !claude.is_empty() {
        args.extend(["--claude", claude]);
    }
    args
}

/// Starts the sweep with `input` as its standard input and does not wait on it; a failure to start is ignored. `env`
/// is the hook's environment with the exports; the `runner` option reaches the sweep as `MEM_RUNNER_OPTION`.
pub(super) fn start(env: &Env, interpreter: &Path, input: &str, runner: &str) {
    let _ = spawn(env, interpreter, input, runner);
}

fn spawn(env: &Env, interpreter: &Path, input: &str, runner: &str) -> std::io::Result<()> {
    // a file, not a pipe: the sweep reads it after the hook has exited
    let mut handoff = tempfile::tempfile()?;
    handoff.write_all(input.as_bytes())?;
    handoff.seek(SeekFrom::Start(0))?;
    let mut command = Command::new(interpreter);
    command
        .args(arguments(&find_claude(env.vars())))
        .env_clear()
        .envs(env.vars())
        .env("MEM_RUNNER_OPTION", runner)
        .stdin(Stdio::from(handoff))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    spawn_detached(&mut command).map(drop)
}

#[cfg(test)]
mod tests {
    use super::{arguments, shebang};

    #[test]
    fn the_arguments_are_the_ones_python_passes() {
        assert_eq!(
            arguments(""),
            ["-P", "-m", "memory_cli", "--bin", "mem-capture", "sweep"]
        );
        assert_eq!(arguments("/bin/claude")[6..], ["--claude", "/bin/claude"]);
    }

    #[test]
    fn the_interpreter_is_a_plain_absolute_shebang_that_exists() {
        let dir = tempfile::tempdir().expect("temp dir");
        let python = dir.path().join("python");
        std::fs::write(&python, "").expect("python");
        let at = |text: String| {
            let launcher = dir.path().join("mem-py");
            std::fs::write(&launcher, text).expect("launcher");
            shebang(&launcher)
        };
        let path = python.to_str().expect("utf-8");
        assert_eq!(at(format!("#!{path}\nimport sys\n")), Some(python.clone()));
        assert_eq!(at(format!("#!{path}\r\n")), Some(python.clone()));
        assert_eq!(at(format!("#!{path} -E\n")), None);
        assert_eq!(at("#!/no/such/python\n".to_owned()), None);
        assert_eq!(at("#!python\n".to_owned()), None);
        assert_eq!(at("import sys\n".to_owned()), None);
    }
}
