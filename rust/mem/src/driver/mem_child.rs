//! The `mem` calls of a run (`mem_child.mem`): the sibling `mem` binary with the store as its working folder,
//! again while it exits busy on the write lock.

use super::Step;
use super::jobs::truncate_failure;
use mem_core::platform::processes::spawn_detached;
use mem_core::platform::write_lock::run_retrying;
use mem_core::platform::{executables, interrupt};
use mem_core::py::{self, PyError};
use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// A finished `mem` call; the texts as Python's `text=True, errors="replace"` reads them.
pub(crate) struct Done {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub(crate) struct Mem<'a> {
    pub exe: &'a Path,
    pub store: &'a Path,
    pub env: &'a HashMap<String, String>,
}

fn text(bytes: &[u8]) -> String {
    py::universal_newlines(&String::from_utf8_lossy(bytes))
}

impl Mem<'_> {
    /// One start; `input` is written to the child's standard input, else the child inherits ours.
    fn once(&self, args: &[&str], input: Option<&str>) -> Option<Done> {
        let mut child = Command::new(PathBuf::from(self.exe))
            .args(args)
            .current_dir(self.store)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::inherit()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_clear()
            .envs(self.env)
            .env("MEM_STORE", self.store)
            .spawn()
            .ok()?;
        if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
            // a thread, so a child that fills its output pipe before it reads cannot block both sides
            let text = text.to_owned();
            std::thread::spawn(move || stdin.write_all(text.as_bytes()));
        }
        let output = child.wait_with_output().ok()?;
        Some(Done {
            // a call ended by a signal has no code; Python shows a negative one: any code but 0, 1 and 6 reads alike
            code: output.status.code().unwrap_or(-1),
            stdout: text(&output.stdout),
            stderr: text(&output.stderr),
        })
    }

    /// `mem_child.mem`: `args` is the argv after `mem`; `MEM_STORE` names the store, whatever `env` holds.
    ///
    /// # Errors
    /// `KeyboardInterrupt` once an interrupt is pending; `OSError: mem could not run` when the binary cannot start.
    pub(crate) fn call(&self, args: &[&str]) -> Result<Done, PyError> {
        self.call_with(args, None)
    }

    /// [`Mem::call`] with `input` on the child's standard input (`mem_child.mem(..., stdin=input)`), the same text on
    /// every retry.
    ///
    /// # Errors
    /// `KeyboardInterrupt` once an interrupt is pending; `OSError: mem could not run` when the binary cannot start.
    pub(crate) fn call_with(&self, args: &[&str], input: Option<&str>) -> Result<Done, PyError> {
        self.call_unless(args, input, interrupt::check, sleep)
    }

    /// [`Mem::call_with`] that no pending interrupt cuts short: a step that has begun and must be completed (the
    /// put-back of the scope guard) or that Python runs in a `finally` (the `mem check` after a backfill session).
    ///
    /// # Errors
    /// `OSError: mem could not run` when the binary cannot start.
    pub(crate) fn call_finishing(
        &self,
        args: &[&str],
        input: Option<&str>,
    ) -> Result<Done, PyError> {
        self.call_unless(args, input, || Ok(()), sleep)
    }

    /// No child starts once `check` fails, a retry included. It is asked after the child too: Ctrl+C at a terminal
    /// reaches the child as well, and its exit is then no failure of the run.
    fn call_unless(
        &self,
        args: &[&str],
        input: Option<&str>,
        check: impl Fn() -> std::io::Result<()>,
        pause: impl FnMut(Duration),
    ) -> Result<Done, PyError> {
        let once = || check().ok().and_then(|()| self.once(args, input));
        let done = run_retrying(once, |done| done.code, |_| {}, pause);
        check().map_err(|error| PyError::new("KeyboardInterrupt", error.to_string()))?;
        done.ok_or_else(|| PyError::new("OSError", "mem could not run"))
    }
}

/// `mem_child.run` with a timeout: the argv `cmd` under `env`, in the caller's folder, `input` on its standard
/// input, again while it exits busy on the write lock. `None` when it could not start, ran past `timeout` or an
/// interrupt is pending.
pub(crate) fn run_timed(
    cmd: &[String],
    env: &HashMap<String, String>,
    input: Option<&str>,
    timeout: Duration,
) -> Option<Done> {
    let once = || {
        interrupt::check().ok()?;
        once_timed(cmd, env, input, timeout)
    };
    run_retrying(once, |done| done.code, |_| {}, sleep)
}

fn once_timed(
    cmd: &[String],
    env: &HashMap<String, String>,
    input: Option<&str>,
    timeout: Duration,
) -> Option<Done> {
    let (exe, args) = cmd.split_first()?;
    let mut child = Command::new(exe)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .envs(env)
        .spawn()
        .ok()?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let text = text.to_owned();
        std::thread::spawn(move || stdin.write_all(text.as_bytes()));
    }
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = drain(child.stdout.take().map(|p| Box::new(p) as _));
    let stderr = drain(child.stderr.take().map(|p| Box::new(p) as _));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().ok()? {
            break status;
        }
        if started.elapsed() >= timeout || interrupt::check().is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        sleep(Duration::from_millis(10));
    };
    Some(Done {
        code: status.code().unwrap_or(-1),
        stdout: text(&stdout.join().ok()?),
        stderr: text(&stderr.join().ok()?),
    })
}

/// `popen_detached` of `program` under exactly `env`, its standard streams closed; a failure to start is ignored.
pub(crate) fn start_detached(program: &Path, args: &[&str], env: &HashMap<String, String>) {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = spawn_detached(&mut command);
}

/// `mem init STORE` as a child of `env` (a self-check's store); whether it succeeded.
pub(crate) fn init_store(exe: &Path, store: &Path, env: &HashMap<String, String>) -> bool {
    Command::new(exe)
        .arg("init")
        .arg(store)
        .stdin(Stdio::null())
        .env_clear()
        .envs(env)
        .output()
        .is_ok_and(|done| done.status.success())
}

/// `mem_child.history_commit`: `mem history commit -m message` when the store is a git repository; `log` hears what
/// it said.
///
/// # Errors
/// What `log` fails with, or `OSError: mem could not run`.
pub(crate) fn history_commit(mem: &Mem, message: &str, log: &dyn Fn(&str) -> Step<()>) -> Step<()> {
    if !mem.store.join(".git").exists() {
        return Ok(());
    }
    let done = mem.call(&["history", "commit", "-m", message])?;
    log(&format!(
        "history commit ({message}): exit {} {} {}",
        done.code,
        py::strip(&done.stdout),
        py::strip(&done.stderr)
    ))
}

/// `subprocess.run([git, "init", "-q"], cwd=folder, check=True)`.
///
/// # Errors
/// `FileNotFoundError` for no `git`, `CalledProcessError` for a failed init, `OSError` for a start that fails.
pub(crate) fn git_init(folder: &Path) -> Step<()> {
    let git = executables::program("git", std::env::var("PATH").ok().as_deref(), false)
        .map_err(|error| mem_core::files::io_error(Path::new("git"), &error))?;
    let status = Command::new(&git)
        .args(["init", "-q"])
        .current_dir(folder)
        .status()
        .map_err(|error| mem_core::files::io_error(Path::new(&git), &error))?;
    if status.success() {
        return Ok(());
    }
    Err(PyError::new(
        "CalledProcessError",
        format!(
            "Command '[{}, 'init', '-q']' returned non-zero exit status {}.",
            py::repr(&git),
            status.code().unwrap_or(-1)
        ),
    ))
}

/// `_problem`: `{what} failed: {(stderr or stdout).strip()[:150]}`.
#[must_use]
pub(crate) fn problem(done: &Done, what: &str) -> String {
    let said = if done.stderr.is_empty() {
        &done.stdout
    } else {
        &done.stderr
    };
    format!("{what} failed: {}", truncate_failure(py::strip(said)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::Mem;
    use mem_core::platform::interrupt;
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::path::Path;

    /// A child that is busy (exit 6) and is interrupted: in its own run, or in the pause before the retry.
    #[test]
    fn an_interrupt_stops_the_retries_and_is_no_failure_of_the_child() {
        let env = HashMap::new();
        let folder = std::env::temp_dir();
        let mem = Mem {
            exe: Path::new("/bin/sh"),
            store: &folder,
            env: &env,
        };
        let (pauses, pending) = (Cell::new(0), Cell::new(false));
        let check = || {
            if pending.get() {
                Err(interrupt::error(2))
            } else {
                Ok(())
            }
        };
        let pause = |_| {
            pauses.set(pauses.get() + 1);
            pending.set(true);
        };
        let ended = mem.call_unless(&["-c", "exit 6"], None, check, pause);
        assert_eq!(
            ended.err().map(|error| error.name),
            Some("KeyboardInterrupt")
        );
        assert_eq!(pauses.get(), 1);

        let asked = Cell::new(0);
        let during = || {
            asked.set(asked.get() + 1);
            if asked.get() > 1 {
                Err(interrupt::error(2))
            } else {
                Ok(())
            }
        };
        let ended = mem.call_unless(&["-c", "exit 130"], None, during, |_| {});
        assert_eq!(
            ended.err().map(|error| error.name),
            Some("KeyboardInterrupt")
        );
    }
}
