//! The detached `mem-capture sweep` (`start_sweep` of `hooks/session_index.py`, `detached.start`): it captures the
//! sessions of this folder left open and never ended, with the hook's input on its standard input.
//!
//! Python starts `<python> -P -m memory_cli --bin mem-capture sweep [--claude PATH]`. The binary runs the same with
//! the interpreter of its sibling `mem-py` launcher (its shebang) and the environment of Python's `child_env`, with
//! the folder of `memory_cli` first on `PYTHONPATH`. That folder is the installation's `site-packages`; a call that
//! needs the sweep where the interpreter or that folder cannot be learned exactly (`installation`) goes to Python
//! before standard input is read.

use crate::installation::Install;
use mem_core::config::Env;
use mem_core::platform::executables::find_claude;
use mem_core::platform::processes::spawn_detached;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};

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
pub(super) fn start(env: &Env, install: &Install, input: &str, runner: &str) {
    let _ = spawn(env, install, input, runner);
}

/// `child_env` of `core/resources.py`: the folder with `memory_cli` first on `PYTHONPATH`.
fn python_path(package_parent: &Path, current: &str) -> String {
    let mut parts = vec![package_parent.to_string_lossy().into_owned()];
    parts.extend(
        current
            .split(':')
            .filter(|part| !part.is_empty())
            .map(str::to_owned),
    );
    parts.join(":")
}

fn spawn(env: &Env, install: &Install, input: &str, runner: &str) -> std::io::Result<()> {
    // a file, not a pipe: the sweep reads it after the hook has exited
    let mut handoff = tempfile::tempfile()?;
    handoff.write_all(input.as_bytes())?;
    handoff.seek(SeekFrom::Start(0))?;
    let mut command = Command::new(install.interpreter());
    command
        .args(arguments(&find_claude(env.vars())))
        .env_clear()
        .envs(env.vars())
        .env("MEM_RUNNER_OPTION", runner)
        .env(
            "PYTHONPATH",
            python_path(
                install.package_parent(),
                env.get_exact("PYTHONPATH").unwrap_or_default(),
            ),
        )
        .stdin(Stdio::from(handoff))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    spawn_detached(&mut command).map(drop)
}

#[cfg(test)]
mod tests {
    use super::{arguments, python_path};

    #[test]
    fn the_arguments_are_the_ones_python_passes() {
        assert_eq!(
            arguments(""),
            ["-P", "-m", "memory_cli", "--bin", "mem-capture", "sweep"]
        );
        assert_eq!(arguments("/bin/claude")[6..], ["--claude", "/bin/claude"]);
    }

    #[test]
    fn the_package_folder_comes_first_on_the_python_path() {
        let folder = std::path::Path::new("/site");
        assert_eq!(python_path(folder, ""), "/site");
        assert_eq!(python_path(folder, "/a::/b"), "/site:/a:/b");
    }
}
