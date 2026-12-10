//! The detached start the hooks share (`hooks/detached.py::start`): a background `mem` or console-script run the hook
//! never waits on.
//!
//! Python starts `<python> -P -m memory_cli [--bin ENTRY] ARGS...` (`resources.mem_command`) with the environment of
//! `child_env`: the folder of `memory_cli` first on `PYTHONPATH`. The binary runs the same with the interpreter of its
//! sibling `mem-py` launcher (its shebang). A hook that needs a start where that interpreter or folder cannot be
//! learned exactly (`installation`) goes to Python before it reads standard input or writes anything.

use mem::installation::Install;
use mem_core::config::Env;
use mem_core::platform::processes::spawn_detached;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// The arguments after the interpreter: `-P -m memory_cli [--bin ENTRY] ARGS...`.
fn arguments<'a>(entry: Option<&'a str>, args: &[&'a str]) -> Vec<&'a str> {
    let mut all = vec!["-P", "-m", "memory_cli"];
    if let Some(entry) = entry {
        all.extend(["--bin", entry]);
    }
    all.extend(args);
    all
}

/// `child_env` of `core/resources.py`: the folder with `memory_cli` first on `PYTHONPATH`.
fn python_path(package_parent: &Path, current: &str, separator: &str) -> String {
    let mut parts = vec![package_parent.to_string_lossy().into_owned()];
    parts.extend(
        current
            .split(separator)
            .filter(|part| !part.is_empty())
            .map(str::to_owned),
    );
    parts.join(separator)
}

/// Starts `entry` (a console script, `None` for `mem`) with `args` and does not wait on it; its output is discarded
/// and a failure to start is ignored. `input` is its standard input (a file it reads after the hook has exited),
/// `None` closes it. `env` is the child's environment, `extra` what is set over it.
pub(super) fn start(
    env: &Env,
    install: &Install,
    entry: Option<&str>,
    args: &[&str],
    input: Option<&str>,
    extra: &[(&str, &str)],
) {
    let _ = spawn(env, install, entry, args, input, extra);
}

fn spawn(
    env: &Env,
    install: &Install,
    entry: Option<&str>,
    args: &[&str],
    input: Option<&str>,
    extra: &[(&str, &str)],
) -> std::io::Result<()> {
    let stdin = match input {
        // a file, not a pipe: the child reads it after the hook has exited
        Some(text) => {
            let mut handoff = tempfile::tempfile()?;
            handoff.write_all(text.as_bytes())?;
            handoff.seek(SeekFrom::Start(0))?;
            Stdio::from(handoff)
        }
        None => Stdio::null(),
    };
    let mut command = Command::new(install.interpreter());
    command
        .args(arguments(entry, args))
        .env_clear()
        .envs(env.vars())
        .envs(extra.iter().copied())
        .env(
            "PYTHONPATH",
            python_path(
                install.package_parent(),
                env.get_exact("PYTHONPATH").unwrap_or_default(),
                if cfg!(windows) { ";" } else { ":" },
            ),
        )
        .stdin(stdin)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // the rest of `resources.child_env` (Windows only): UTF-8 mode unless set, and `harden_env`
    if cfg!(windows) {
        if env.get_exact("PYTHONUTF8").is_none() {
            command.env("PYTHONUTF8", "1");
        }
        command.env(mem_core::platform::executables::NO_CWD_EXE, "1");
    }
    spawn_detached(&mut command).map(drop)
}

#[cfg(test)]
mod tests {
    use super::{arguments, python_path};

    #[test]
    fn the_arguments_are_the_ones_python_passes() {
        assert_eq!(
            arguments(Some("mem-capture"), &["sweep"]),
            ["-P", "-m", "memory_cli", "--bin", "mem-capture", "sweep"]
        );
        assert_eq!(
            arguments(None, &["history", "commit"]),
            ["-P", "-m", "memory_cli", "history", "commit"]
        );
    }

    #[test]
    fn the_package_folder_comes_first_on_the_python_path() {
        let folder = std::path::Path::new("/site");
        assert_eq!(python_path(folder, "", ":"), "/site");
        assert_eq!(python_path(folder, "/a::/b", ":"), "/site:/a:/b");
        // Windows separates with `;`, and a `:` there is a drive
        let folder = std::path::Path::new(r"C:\site");
        assert_eq!(
            python_path(folder, r"D:\a;;E:\b", ";"),
            r"C:\site;D:\a;E:\b"
        );
    }
}
