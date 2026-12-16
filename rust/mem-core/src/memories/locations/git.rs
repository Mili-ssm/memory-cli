//! The git calls of location resolution (`locations._toplevel`, `_main_worktree`, `_git_urls`): the same commands,
//! one timeout each, any failure is `None`.

use crate::config::Env;
use crate::platform::executables::program;
use crate::py::{splitlines, strip};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// `locations.GIT_TIMEOUT`: per call that reads a repository's configuration.
pub(super) const CONFIG_TIMEOUT: Duration = Duration::from_secs(2);

/// What a finished git call printed and returned.
struct Finished {
    code: i32,
    stdout: Vec<u8>,
}

/// `git -C cwd args...`; `None` when git cannot start, is killed after `timeout` or ends by a signal. With `env`,
/// git runs as `_git_urls` and `_is_submodule` run it: in exactly that environment plus `PATH` of the process, and
/// `LC_ALL=C`; without, it inherits the process environment.
fn run(
    cwd: &Path,
    args: &[&str],
    timeout: Option<Duration>,
    env: Option<&Env>,
) -> Option<Finished> {
    let mut command = Command::new(program("git", None, false).ok()?);
    if let Some(env) = env {
        command.env_clear();
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path);
        }
        command.envs(env.vars()).env("LC_ALL", "C");
    }
    let mut child = command
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        out.read_to_end(&mut bytes).ok().map(|_| bytes)
    });
    let deadline = timeout.map(|t| Instant::now() + t);
    let status = loop {
        let Ok(state) = child.try_wait() else {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        };
        match state {
            Some(status) => break status,
            None if deadline.is_some_and(|d| Instant::now() >= d) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => thread::sleep(Duration::from_millis(1)),
        }
    };
    Some(Finished {
        code: status.code()?,
        stdout: reader.join().ok()??,
    })
}

/// The UTF-8 stdout of a call that succeeds; `None` on any failure or timeout.
fn stdout_of(cwd: &Path, args: &[&str], timeout: Option<Duration>) -> Option<String> {
    let done = run(cwd, args, timeout, None)?;
    (done.code == 0)
        .then(|| String::from_utf8(done.stdout).ok())
        .flatten()
}

/// `Path(text)` of a path git printed: on Windows git writes `/` where a `WindowsPath` holds and prints `\`.
pub(crate) fn git_path(text: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(text.replace('/', "\\"))
    } else {
        PathBuf::from(text)
    }
}

/// `_toplevel`.
fn toplevel(cwd: &Path, timeout: Option<Duration>) -> Option<PathBuf> {
    let out = stdout_of(cwd, &["rev-parse", "--show-toplevel"], timeout)?;
    let line = strip(&out);
    (!line.is_empty()).then(|| git_path(line))
}

/// `_main_worktree`: the first worktree git lists (its folder, even for a submodule).
pub(crate) fn main_worktree(cwd: &Path, timeout: Option<Duration>) -> Option<PathBuf> {
    let out = stdout_of(cwd, &["worktree", "list", "--porcelain"], timeout)?;
    let first = out.lines().find_map(|l| l.strip_prefix("worktree "))?;
    let first = git_path(first);
    if first.join(".git").exists() {
        Some(first)
    } else {
        toplevel(cwd, timeout)
    }
}

/// `_git_common_dir`: the absolute common directory of the repository of `project`, with no time limit;
/// `None` on any failure.
pub(crate) fn common_dir(project: &Path) -> Option<PathBuf> {
    let out = stdout_of(
        project,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        None,
    )?;
    let line = strip(&out);
    (!line.is_empty()).then(|| git_path(line))
}

/// The git call of `_tracked_names`: the NUL-separated paths git tracks under `.memory/`, within two seconds;
/// `None` when git is missing, fails or times out.
pub(crate) fn tracked_listing(project: &Path) -> Option<Vec<u8>> {
    let done = run(
        project,
        &["ls-files", "-z", "--recurse-submodules", "--", ".memory"],
        Some(Duration::from_secs(2)),
        None,
    )?;
    (done.code == 0).then_some(done.stdout)
}

/// `_git_urls`: the `remote.<name>.url` lines of the configuration. `Some(empty)` when no key matches (git exits
/// with 1), `None` when git fails or times out.
pub(super) fn url_lines(project: &Path, env: &Env) -> Option<Vec<String>> {
    let done = run(
        project,
        &["config", "--get-regexp", r"^remote\..*\.url$"],
        Some(CONFIG_TIMEOUT),
        Some(env),
    )?;
    match done.code {
        1 => Some(Vec::new()),
        0 => {
            let text = String::from_utf8(done.stdout).ok()?;
            Some(splitlines(&text).into_iter().map(str::to_owned).collect())
        }
        _ => None,
    }
}

/// `_is_submodule`: the repository is a submodule, or git cannot say (it is not linked on a guess).
pub(super) fn is_submodule(project: &Path, env: &Env) -> bool {
    let done = run(
        project,
        &["rev-parse", "--show-superproject-working-tree"],
        Some(CONFIG_TIMEOUT),
        Some(env),
    );
    done.is_none_or(|done| {
        done.code != 0 || !strip(&String::from_utf8_lossy(&done.stdout)).is_empty()
    })
}
