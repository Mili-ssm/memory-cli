//! The `mem` calls of a run (`mem_child.mem`): the sibling `mem` binary with the store as its working folder,
//! again while it exits busy on the write lock.

use super::Step;
use super::jobs::truncate_failure;
use mem_core::platform::processes::spawn_detached;
use mem_core::platform::write_lock::run_retrying;
use mem_core::platform::{capture, executables, interrupt};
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

/// What [`run_bounded`] runs a child with: the environment as it is, a working folder and a time limit.
pub(crate) struct Bounded<'a> {
    pub exe: &'a Path,
    pub env: &'a HashMap<String, String>,
    pub cwd: &'a Path,
    pub timeout: Duration,
    /// Hears the retries and a child that could not run.
    pub note: &'a dyn Fn(&str),
}

/// `mem_child.run`: `mem ARGS` with `input` on its standard input, again while it exits busy on the write lock.
/// `None` when it could not run, ran past its limit, or an interrupt is pending (which also kills a running one).
pub(crate) fn run_bounded(child: &Bounded<'_>, args: &[&str], input: Option<&str>) -> Option<Done> {
    let failed = |why: &str| (child.note)(&format!("mem could not run ({why})"));
    let attempt = || {
        if interrupt::requested().is_some() {
            return None;
        }
        let Some(exe) = child.exe.to_str() else {
            failed("OSError");
            return None;
        };
        let cmd: Vec<String> = std::iter::once(exe)
            .chain(args.iter().copied())
            .map(str::to_owned)
            .collect();
        match capture::run_captured(
            &cmd,
            child.cwd,
            child.env,
            input.map(str::as_bytes),
            child.timeout,
            &Instant::now,
        ) {
            Ok(done) if done.timed_out => failed("TimeoutExpired"),
            Ok(done) => {
                return Some(Done {
                    code: done
                        .code
                        .unwrap_or_else(|| done.signal.map_or(-1, |signal| -signal)),
                    stdout: text(&done.stdout),
                    stderr: text(&done.stderr),
                });
            }
            Err(_) => failed("OSError"),
        }
        None
    };
    run_retrying(attempt, |done| done.code, |line| (child.note)(line), sleep)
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

/// What one bounded `mem` call comes to besides a [`Done`].
pub(crate) enum NotRun {
    /// An interrupt was pending: no child started, or the child's tree was killed.
    Interrupted,
    /// The program could not be launched or did not end in time: Python's `OSError` / `TimeoutExpired` and its text.
    Failed(&'static str, String),
}

impl Mem<'_> {
    /// One `mem` call that does not retry and ends within `timeout` (its whole process tree is killed past it): the
    /// applied verdicts of a research run. No shell; the launch is refused first when it is a Windows script with an
    /// unsafe character; the child gets exactly `env` and `MEM_STORE`.
    ///
    /// # Errors
    /// [`NotRun`]: the interrupt, a launch that fails, a timeout or an output over 1 MiB.
    pub(crate) fn call_bounded(&self, args: &[&str], timeout: Duration) -> Result<Done, NotRun> {
        self.call_bounded_until(args, timeout, &interrupt::requested)
    }

    /// [`Self::call_bounded`] with the interrupt source named (a test passes its own).
    fn call_bounded_until(
        &self,
        args: &[&str],
        timeout: Duration,
        requested: &dyn Fn() -> Option<i32>,
    ) -> Result<Done, NotRun> {
        let cmd: Vec<String> = std::iter::once(self.exe.to_string_lossy().into_owned())
            .chain(args.iter().map(|each| (*each).to_owned()))
            .collect();
        executables::refuse_unsafe_script(&cmd)
            .map_err(|error| NotRun::Failed("OSError", error.to_string()))?;
        let mut env = self.env.clone();
        env.insert(
            "MEM_STORE".to_owned(),
            self.store.to_string_lossy().into_owned(),
        );
        let caps = capture::Caps {
            stdout: 1 << 20,
            stderr: 1 << 20,
        };
        if requested().is_some() {
            return Err(NotRun::Interrupted);
        }
        let done = capture::run_captured_capped_until(
            &cmd,
            self.store,
            &env,
            None,
            timeout,
            &Instant::now,
            caps,
            requested,
        )
        .map_err(|error| {
            if interrupt::of(&error).is_some() {
                NotRun::Interrupted
            } else {
                NotRun::Failed("OSError", error.to_string())
            }
        })?;
        bounded(&done, timeout, requested().is_some())
    }
}

/// What an ended child of [`Mem::call_bounded`] comes to; `interrupted` is whether an interrupt is pending by then.
fn bounded(done: &capture::Captured, timeout: Duration, interrupted: bool) -> Result<Done, NotRun> {
    // Ctrl+C reaches the child as well, and its exit is then no failure; one that had ended well did its work
    if interrupted && (done.timed_out || done.code != Some(0)) {
        return Err(NotRun::Interrupted);
    }
    if done.timed_out {
        let seconds = timeout.as_secs();
        return Err(NotRun::Failed(
            "TimeoutExpired",
            format!("mem timed out after {seconds} seconds"),
        ));
    }
    if done.over_cap {
        return Err(NotRun::Failed(
            "OSError",
            "mem wrote more than 1 MiB".to_owned(),
        ));
    }
    Ok(Done {
        code: done.code.unwrap_or(-1),
        stdout: text(&done.stdout),
        stderr: text(&done.stderr),
    })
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
    commit(mem, message, log, false)
}

/// [`history_commit`] that a pending interrupt does not cut short: the commit Python makes in a `finally`.
///
/// # Errors
/// What `log` fails with, or `OSError: mem could not run`.
pub(crate) fn history_commit_finishing(
    mem: &Mem,
    message: &str,
    log: &dyn Fn(&str) -> Step<()>,
) -> Step<()> {
    commit(mem, message, log, true)
}

fn commit(mem: &Mem, message: &str, log: &dyn Fn(&str) -> Step<()>, finishing: bool) -> Step<()> {
    if !mem.store.join(".git").exists() {
        return Ok(());
    }
    let args = ["history", "commit", "-m", message];
    let done = if finishing {
        mem.call_finishing(&args, None)?
    } else {
        mem.call(&args)?
    };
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
    use super::{Done, Mem, NotRun, bounded};
    use mem_core::platform::{capture, interrupt};
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::path::Path;
    use std::time::{Duration, Instant};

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

    fn sh_in<'a>(folder: &'a Path, env: &'a HashMap<String, String>) -> Mem<'a> {
        Mem {
            exe: Path::new("/bin/sh"),
            store: folder,
            env,
        }
    }

    #[test]
    fn a_call_past_its_limit_is_killed_and_reported_as_a_timeout() {
        let (env, folder) = (HashMap::new(), std::env::temp_dir());
        let started = Instant::now();
        let ended =
            sh_in(&folder, &env).call_bounded(&["-c", "sleep 30"], Duration::from_millis(300));
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(matches!(ended, Err(NotRun::Failed("TimeoutExpired", _))));
    }

    #[test]
    fn a_call_within_its_limit_returns_its_code_and_stderr() {
        let (env, folder) = (HashMap::new(), std::env::temp_dir());
        let ended = sh_in(&folder, &env)
            .call_bounded(&["-c", "echo no >&2; exit 3"], Duration::from_secs(20));
        let done = ended.ok().expect("the call ended");
        assert_eq!((done.code, done.stderr.as_str()), (3, "no\n"));
    }

    #[test]
    fn an_interrupt_before_or_during_a_call_is_no_failure_and_starts_no_child() {
        let (env, folder) = (HashMap::new(), std::env::temp_dir());
        let mem = sh_in(&folder, &env);
        let marker = folder.join(format!("mem-child-never-{}", std::process::id()));
        let touch = format!("touch {}", marker.display());
        let before = mem.call_bounded_until(&["-c", &touch], Duration::from_secs(20), &|| Some(2));
        assert!(matches!(before, Err(NotRun::Interrupted)));
        assert!(!marker.exists());

        let asked = Cell::new(0);
        let during = || {
            asked.set(asked.get() + 1);
            (asked.get() > 2).then_some(2)
        };
        let started = Instant::now();
        let cut = mem.call_bounded_until(&["-c", "sleep 30"], Duration::from_secs(25), &during);
        assert!(matches!(cut, Err(NotRun::Interrupted)));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn a_call_that_ended_well_as_the_interrupt_came_is_counted_as_done() {
        let ended = |code: Option<i32>, timed_out: bool| capture::Captured {
            stdout: b"written".to_vec(),
            stderr: Vec::new(),
            timed_out,
            over_cap: false,
            code,
            signal: None,
        };
        let limit = Duration::from_secs(1);
        let done = bounded(&ended(Some(0), false), limit, true);
        assert!(matches!(done, Ok(Done { code: 0, .. })));
        for (code, timed_out) in [(Some(130), false), (None, false), (None, true)] {
            let cut = bounded(&ended(code, timed_out), limit, true);
            assert!(matches!(cut, Err(NotRun::Interrupted)), "{code:?}");
        }
    }
}
