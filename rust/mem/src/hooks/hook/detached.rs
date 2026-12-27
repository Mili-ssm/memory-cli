//! The detached start the hooks share (`hooks/detached.py::start`): a background `mem` or console-script run the hook
//! never waits on.
//!
//! It runs the native binary beside this executable (`driver::native_binary`). Where that file is missing, this
//! executable runs itself (`driver::SELF_ENTRY`), so no interpreter is needed. The environment is `child_env`'s: the
//! folder of `memory_cli` first on `PYTHONPATH` when it is known, as a child may still hand over to Python.

use mem::driver::{SELF_ENTRY, native_binary};
use mem::installation;
use mem_core::config::Env;
use mem_core::platform::processes::{kill_tree, spawn_detached};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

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

/// What a start runs, found before the hook reads or writes anything.
pub(super) struct Target {
    program: PathBuf,
    /// The words before the run's own: none for a native binary of its own.
    prefix: Vec<String>,
    package_parent: Option<PathBuf>,
}

/// The words that make this binary run `entry` itself.
fn own_words(entry: Option<&str>) -> Vec<String> {
    entry.map_or_else(Vec::new, |entry| {
        vec![SELF_ENTRY.to_owned(), entry.to_owned()]
    })
}

/// What runs `entry` (a console script, `None` for `mem`): its native binary, else this executable; `None` only when
/// the running executable cannot be found.
pub(super) fn target(env: &Env, entry: Option<&str>) -> Option<Target> {
    let package_parent = installation::install(env).map(|i| i.package_parent().to_owned());
    let (program, prefix) = match native_binary(entry, env) {
        Some(program) => (program, Vec::new()),
        None => (std::env::current_exe().ok()?, own_words(entry)),
    };
    Some(Target {
        program,
        prefix,
        package_parent,
    })
}

/// Starts `target` with `args` and does not wait on it; its output is discarded and a failure to start is ignored.
/// `input` is its standard input (a file it reads after the hook has exited), `None` closes it. `env` is the child's
/// environment, `extra` what is set over it.
pub(super) fn start(
    env: &Env,
    target: &Target,
    args: &[&str],
    input: Option<&str>,
    extra: &[(&str, &str)],
) {
    let _ = spawn(env, target, args, input, extra);
}

/// [`start`] that returns the child, or why it could not start.
pub(super) fn spawn(
    env: &Env,
    target: &Target,
    args: &[&str],
    input: Option<&str>,
    extra: &[(&str, &str)],
) -> std::io::Result<Child> {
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
    let mut command = Command::new(&target.program);
    command
        .args(&target.prefix)
        .args(args)
        .env_clear()
        .envs(env.vars())
        .envs(extra.iter().copied())
        .stdin(stdin)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(package_parent) = &target.package_parent {
        command.env(
            "PYTHONPATH",
            python_path(
                package_parent,
                env.get_exact("PYTHONPATH").unwrap_or_default(),
                if cfg!(windows) { ";" } else { ":" },
            ),
        );
    }
    // the rest of `resources.child_env` (Windows only): UTF-8 mode unless set, and `harden_env`
    if cfg!(windows) {
        if env.get_exact("PYTHONUTF8").is_none() {
            command.env("PYTHONUTF8", "1");
        }
        command.env(mem_core::platform::executables::NO_CWD_EXE, "1");
    }
    spawn_detached(&mut command)
}

/// Runs `target` with `args` and its streams closed for at most `limit`, then kills its whole tree
/// (`hooks/detached.py::run_bounded`). A start that fails is ignored.
pub(super) fn run_bounded(
    env: &Env,
    target: &Target,
    args: &[&str],
    extra: &[(&str, &str)],
    limit: Duration,
) {
    let deadline = Instant::now() + limit;
    let Ok(mut child) = spawn(env, target, args, None, extra) else {
        return;
    };
    if wait_until(&mut child, deadline).is_none() {
        let _ = kill_tree(&mut child, true);
        let _ = wait_until(&mut child, Instant::now() + Duration::from_secs(1));
    }
}

/// The exit status of `child`, polled until `deadline`; `None` when it still runs then.
pub(super) fn wait_until(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::{own_words, python_path};

    #[test]
    fn the_binary_names_the_entry_it_runs_itself() {
        assert_eq!(own_words(Some("mem-capture")), ["__entry", "mem-capture"]);
        assert_eq!(own_words(None), Vec::<String>::new());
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
