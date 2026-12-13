//! Mirrors `memory_cli/core/store_history/git_run.py` (`_env`, `_run`, `_git`, `_git_commit`, `GitError`), without the
//! sync deadline (a commit has none: every call gets `TIMEOUT`).
//!
//! Running git is an operating-system effect, so it sits behind [`Runner`]: the real one is [`Process`], a test
//! passes a fake that answers from a script. A [`Fault`] carries the text Python's exception would have.

use crate::files;
use crate::platform::{executables, processes};
use crate::py;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub const TIMEOUT: Duration = Duration::from_secs(10);
const TIMEOUT_SECONDS: u64 = 10;

/// Every git call that writes or hashes file content passes these: a user's signing or hooks cannot hang a commit,
/// and git's line-end conversion cannot change a store file.
pub const FLAGS: [&str; 8] = [
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=",
    "-c",
    "core.autocrlf=false",
    "-c",
    "core.eol=lf",
];

const FALLBACK_IDENTITY: [(&str, &str); 2] =
    [("user.name", "mem"), ("user.email", "mem@localhost")];
/// `_run` keeps only git's last stderr line, and "Author identity unknown" is its first: the "fatal:" line is the one
/// to match.
const NO_IDENTITY: [&str; 3] = [
    "unable to auto-detect",
    "auto-detection is disabled",
    "empty ident",
];
const KEPT: [&str; 2] = ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"];

/// `GitError`: the text a failed git call reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitError(pub String);

/// What a finished git process left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The exit status; a signal is the negative signal number, as Python's `returncode`.
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// A git call that did not finish: `str(exception)` of the `TimeoutExpired` or the `OSError` Python raises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    Timeout(String),
    Spawn(String),
}

/// Runs git for one store with the given arguments (after `-C STORE` and the flags).
pub trait Runner {
    /// # Errors
    /// A [`Fault`] when git could not start or ran past `TIMEOUT`.
    fn run(&self, args: &[String]) -> Result<Output, Fault>;
}

/// The names of the environment variables git must not see: every `GIT_*` that could redirect the repository,
/// index or work tree, except the two config choices (`_env`). On Windows names are compared upper-cased, as
/// Python's `os.environ` keys them.
#[must_use]
pub fn env_removals(windows: bool, names: &[OsString]) -> Vec<OsString> {
    names
        .iter()
        .filter(|name| {
            let name = name.to_string_lossy();
            let key = if windows {
                name.to_uppercase()
            } else {
                name.into_owned()
            };
            key.starts_with("GIT_") && !KEPT.contains(&key.as_str())
        })
        .cloned()
        .collect()
}

/// The `TimeoutExpired` text: `Command '[...]' timed out after 10 seconds`, the command as Python's list repr.
fn timeout_text(argv: &[String]) -> String {
    let items: Vec<String> = argv
        .iter()
        .map(|word| {
            let mut out = String::new();
            py::repr::repr_str(&mut out, word);
            out
        })
        .collect();
    format!(
        "Command '[{}]' timed out after {TIMEOUT_SECONDS} seconds",
        items.join(", ")
    )
}

/// The real git: the resolved program, the store, the environment of the process without the `GIT_*` variables.
#[derive(Clone)]
pub struct Process {
    program: String,
    store: PathBuf,
    removals: Vec<OsString>,
    timeout: Duration,
    /// A working tree, not a store: git runs in `store` as its current folder with no flags, the environment of
    /// the process (plus `GIT_LITERAL_PATHSPECS`) and the locale of the user (`syntheses/project.py` `_git`).
    tree: bool,
    /// No `-C STORE`: the call names its own files (`git merge-file`), after the flags.
    bare: bool,
}

/// `project._git`'s `GIT_TIMEOUT`.
const TREE_TIMEOUT: Duration = Duration::from_secs(2);

impl Process {
    /// `None` when there is no git on an absolute `PATH` entry (Python's `executables.program` raises there).
    #[must_use]
    pub fn new(store: PathBuf) -> Option<Self> {
        let program = executables::resolve("git", None, false)?;
        let names: Vec<OsString> = std::env::vars_os().map(|(name, _)| name).collect();
        Some(Self {
            program,
            store,
            removals: env_removals(cfg!(windows), &names),
            timeout: TIMEOUT,
            tree: false,
            bare: false,
        })
    }

    /// The git of the merge driver: the flags and the environment of a store call, but no store folder (the
    /// arguments name the files). `None` when there is no git on an absolute `PATH` entry.
    #[must_use]
    pub fn without_store() -> Option<Self> {
        Some(Self {
            store: PathBuf::new(),
            bare: true,
            ..Self::new(PathBuf::new())?
        })
    }

    /// The git of `project._git`: runs in `tree`, keeps every `GIT_*` variable, sets `GIT_LITERAL_PATHSPECS=1`, two
    /// seconds a call. `None` when there is no git on an absolute `PATH` entry (Python treats that as a failed call).
    #[must_use]
    pub fn in_tree(tree: PathBuf) -> Option<Self> {
        Some(Self {
            program: executables::resolve("git", None, false)?,
            store: tree,
            removals: Vec::new(),
            timeout: TREE_TIMEOUT,
            tree: true,
            bare: false,
        })
    }

    /// The same git with another timeout for each call (the sync clamps it to the time its budget has left).
    #[must_use]
    pub fn with_timeout(&self, timeout: Duration) -> Self {
        Self {
            timeout,
            ..self.clone()
        }
    }

    fn argv(&self, args: &[String]) -> Vec<String> {
        if self.tree {
            return std::iter::once(self.program.clone())
                .chain(args.iter().cloned())
                .collect();
        }
        let store = (!self.bare).then(|| ["-C".to_owned(), self.store.display().to_string()]);
        std::iter::once(self.program.clone())
            .chain(store.into_iter().flatten())
            .chain(FLAGS.iter().map(|flag| (*flag).to_owned()))
            .chain(args.iter().cloned())
            .collect()
    }
}

/// Reads a pipe to its end on a thread of its own and sends the bytes: the caller waits for them against its
/// deadline, as `subprocess.run(timeout=...)` does, instead of joining a thread a stray child keeps open.
fn drain(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = send.send(bytes);
    });
    receive
}

/// The bytes of a pipe, `None` when it stayed open past `deadline`.
fn collect(pipe: Option<mpsc::Receiver<Vec<u8>>>, deadline: Instant) -> Option<Vec<u8>> {
    let Some(pipe) = pipe else {
        return Some(Vec::new());
    };
    pipe.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return -signal;
    }
    status.code().unwrap_or(-1)
}

/// Waits for `child` and its pipes up to `timeout`; `None` when it ran past it (the caller kills it).
///
/// git exiting is not enough: a child it left (a hook, `gc --auto`) may hold the pipes open, and Python's read is
/// bounded by the same deadline.
fn wait_for(child: &mut Child, timeout: Duration) -> std::io::Result<Option<Output>> {
    let out = child.stdout.take().map(drain);
    let err = child.stderr.take().map(drain);
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => break None,
            None => thread::sleep(Duration::from_millis(5)),
        }
    };
    Ok(status.and_then(|status| {
        Some(Output {
            code: exit_code(status),
            stdout: collect(out, deadline)?,
            stderr: collect(err, deadline)?,
        })
    }))
}

impl Runner for Process {
    fn run(&self, args: &[String]) -> Result<Output, Fault> {
        let full = self.argv(args);
        let mut command = Command::new(&self.program);
        command
            .args(&full[1..])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if self.tree {
            command
                .current_dir(&self.store)
                .env("GIT_LITERAL_PATHSPECS", "1");
        } else {
            command.env("LC_ALL", "C"); // git's text is matched in English, whatever the user's locale
        }
        for name in &self.removals {
            command.env_remove(OsStr::new(name));
        }
        let mut child = command.spawn().map_err(|error| {
            Fault::Spawn(files::io_error(self.program.as_ref(), &error).message)
        })?;
        let finished = match wait_for(&mut child, self.timeout) {
            Ok(finished) => finished,
            Err(error) => {
                let _ = child.kill();
                return Err(Fault::Spawn(
                    files::io_error(self.program.as_ref(), &error).message,
                ));
            }
        };
        finished.ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            Fault::Timeout(timeout_text(&full))
        })
    }
}

impl Process {
    /// `sync._run_grouped`: one call that never prompts, reads no standard input and runs in a process group of
    /// its own, killed with all its children at `timeout`. `None` when it timed out; code `-1` with no output when
    /// git cannot start.
    #[must_use]
    pub fn run_grouped(&self, args: &[String], timeout: Duration) -> Option<Output> {
        let full = self.argv(args);
        let mut command = Command::new(&self.program);
        command
            .args(&full[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("LC_ALL", "C");
        for name in &self.removals {
            command.env_remove(OsStr::new(name));
        }
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("SSH_ASKPASS_REQUIRE", "never");
        let Ok(mut child) = processes::spawn_detached(&mut command) else {
            return Some(Output {
                code: -1,
                stdout: Vec::new(),
                stderr: Vec::new(),
            });
        };
        let finished = wait_for(&mut child, timeout).ok().flatten();
        if finished.is_none() {
            let _ = processes::kill_tree(&mut child, true);
            let _ = child.wait();
        }
        finished
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A git call that failed, and whether it was killed at its timeout (`GitTimeoutError`: it may have written part of
/// what it was doing) or only failed (`GitError`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub error: GitError,
    pub timeout: bool,
}

/// `_run`, with the kind of failure kept: the output of a call that exited 0.
///
/// # Errors
/// `git ARG0: <fault>` for a timeout or a spawn failure; `git ARG0 failed: <last line>` for a non-zero exit.
pub fn attempt(runner: &dyn Runner, args: &[&str]) -> Result<Output, Failure> {
    let owned: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let done = runner.run(&owned).map_err(|fault| {
        let (Fault::Timeout(why) | Fault::Spawn(why)) = &fault;
        Failure {
            error: GitError(format!("git {}: {why}", args[0])),
            timeout: matches!(fault, Fault::Timeout(_)),
        }
    })?;
    if done.code != 0 {
        let raw = if done.stderr.is_empty() {
            &done.stdout
        } else {
            &done.stderr
        };
        let raw = text(raw);
        let last = py::splitlines(py::strip(&raw)).last().copied();
        return Err(Failure {
            error: GitError(match last {
                Some(line) => format!("git {} failed: {line}", args[0]),
                None => format!("git {} failed", args[0]),
            }),
            timeout: false,
        });
    }
    Ok(done)
}

/// `_run`: the output of a call that exited 0.
///
/// # Errors
/// `git ARG0: <fault>` for a timeout or a spawn failure; `git ARG0 failed: <last line>` for a non-zero exit.
pub fn checked(runner: &dyn Runner, args: &[&str]) -> Result<Output, GitError> {
    attempt(runner, args).map_err(|failure| failure.error)
}

/// `_git`: the standard output of a call that exited 0, as text.
///
/// # Errors
/// As [`checked`].
pub fn git(runner: &dyn Runner, args: &[&str]) -> Result<String, GitError> {
    checked(runner, args).map(|done| text(&done.stdout))
}

fn is_set(runner: &dyn Runner, key: &str) -> bool {
    git(runner, &["config", "--get", key]).is_ok_and(|value| !py::strip(&value).is_empty())
}

/// `_git_commit`: `git commit`; when git has no identity for the store, once more with a fallback for each key that
/// is unset. A configured name or email is never replaced.
///
/// # Errors
/// As [`checked`].
pub fn commit(runner: &dyn Runner, message: &str) -> Result<(), GitError> {
    let Err(error) = git(runner, &["commit", "-q", "-m", message]) else {
        return Ok(());
    };
    if !NO_IDENTITY.iter().any(|needle| error.0.contains(needle)) {
        return Err(error);
    }
    let fallback: Vec<String> = FALLBACK_IDENTITY
        .iter()
        .filter(|(key, _)| !is_set(runner, key))
        .flat_map(|(key, value)| ["-c".to_owned(), format!("{key}={value}")])
        .collect();
    let mut args: Vec<&str> = fallback.iter().map(String::as_str).collect();
    args.extend(["commit", "-q", "-m", message]);
    git(runner, &args).map(|_| ())
}

/// The raw `diff --cached --quiet` of `_commit_staged`: a `TimeoutExpired` or `OSError` is not prefixed with the
/// subcommand there.
///
/// # Errors
/// The bare text of the fault.
pub fn raw(runner: &dyn Runner, args: &[&str]) -> Result<Output, GitError> {
    let owned: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    runner.run(&owned).map_err(|fault| match fault {
        Fault::Timeout(why) | Fault::Spawn(why) => GitError(why),
    })
}

pub(crate) fn output_text(done: &Output) -> (String, String) {
    (text(&done.stdout), text(&done.stderr))
}

#[cfg(test)]
pub(crate) mod tests;
