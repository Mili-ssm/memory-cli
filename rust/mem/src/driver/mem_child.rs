//! The `mem` children of a run, all started by [`run`] under its [`Limits`]; [`Mem`] is the sibling `mem` binary with
//! the store as its working folder (`mem_child.mem`).

use super::Step;
use super::jobs::truncate_failure;
use mem_core::platform::processes::spawn_detached;
use mem_core::platform::write_lock::run_retrying;
use mem_core::platform::{capture, executables, interrupt};
use mem_core::py::{self, PyError};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

/// How long a `mem` child with no shorter limit of its own may run. No driver's command runs a model, so none takes
/// this long unless it is stuck.
pub(crate) const MEM_LIMIT: Duration = Duration::from_secs(600);

/// How long an interrupted child may still take to end by itself: it may be writing several files, and a kill in the
/// middle leaves the store half changed.
const GRACE: Duration = Duration::from_secs(5);

/// What one `mem` child may take.
#[derive(Clone, Copy)]
pub(crate) struct Limits<'a> {
    /// Its whole process tree is killed past this.
    pub time: Duration,
    /// The most bytes of each of its pipes; past them the tree is killed.
    pub output: usize,
    /// Start it again while it exits busy on the write lock.
    pub retry_busy: bool,
    /// The pending interrupt that stops it, [`GRACE`] after it is seen; a step that must be completed passes one that never comes.
    pub interrupted: &'a dyn Fn() -> Option<i32>,
}

impl Limits<'static> {
    /// `time`, any output, the busy retry, stopped by an interrupt.
    pub(crate) const fn within(time: Duration) -> Self {
        Self {
            time,
            output: usize::MAX,
            retry_busy: true,
            interrupted: &interrupt::requested,
        }
    }
}

/// What [`run`] starts: the argv, its working folder, exactly its environment and the text on its standard input
/// (none: closed).
pub(crate) struct Child<'a> {
    pub cmd: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a HashMap<String, String>,
    pub input: Option<&'a str>,
}

/// What a `mem` child comes to besides a [`Done`].
pub(crate) enum NotRun {
    /// An interrupt was pending: no child started, or the child failed or was killed after it.
    Interrupted,
    /// The program could not be launched, did not end in time or wrote too much: Python's name of the error
    /// (`OSError` / `TimeoutExpired`) and its text.
    Failed(&'static str, String),
}

/// `mem_child.run`: `child` run to its end within `limits`. The launch is refused first when it is a Windows script
/// with an unsafe character. `note` hears the busy retries, `pause` waits between them.
///
/// # Errors
/// [`NotRun`].
pub(crate) fn run(
    child: &Child<'_>,
    limits: &Limits<'_>,
    note: &dyn Fn(&str),
    pause: impl FnMut(Duration),
) -> Result<Done, NotRun> {
    let attempt = || Some(once(child, limits));
    let busy = |done: &Result<Done, NotRun>| {
        done.as_ref()
            .ok()
            .filter(|_| limits.retry_busy)
            .map_or(0, |done| done.code)
    };
    run_retrying(attempt, busy, |line| note(line), pause)
        .unwrap_or_else(|| Err(NotRun::Failed("OSError", "mem could not run".to_owned())))
}

fn once(child: &Child<'_>, limits: &Limits<'_>) -> Result<Done, NotRun> {
    let failed = |error: std::io::Error| {
        if interrupt::of(&error).is_some() {
            NotRun::Interrupted
        } else {
            NotRun::Failed("OSError", error.to_string())
        }
    };
    if (limits.interrupted)().is_some() {
        return Err(NotRun::Interrupted);
    }
    executables::refuse_unsafe_script(child.cmd).map_err(failed)?;
    let seen = Cell::new(None);
    let out_of_grace = || {
        let signal = (limits.interrupted)()?;
        let since = seen.get().unwrap_or_else(Instant::now);
        seen.set(Some(since));
        (since.elapsed() >= GRACE).then_some(signal)
    };
    let caps = capture::Caps {
        stdout: limits.output,
        stderr: limits.output,
    };
    let done = capture::run_captured_capped_until(
        child.cmd,
        child.cwd,
        child.env,
        child.input.map(str::as_bytes),
        limits.time,
        &Instant::now,
        caps,
        &out_of_grace,
    )
    .map_err(failed)?;
    ended(&done, limits, (limits.interrupted)().is_some())
}

/// What an ended child comes to; `interrupted` is whether an interrupt is pending by then.
fn ended(done: &capture::Captured, limits: &Limits<'_>, interrupted: bool) -> Result<Done, NotRun> {
    // Ctrl+C can reach the child as well, and its exit is then no failure; one that had ended well did its work
    if interrupted && (done.timed_out || done.code != Some(0)) {
        return Err(NotRun::Interrupted);
    }
    if done.timed_out {
        let seconds = limits.time.as_secs();
        return Err(NotRun::Failed(
            "TimeoutExpired",
            format!("mem timed out after {seconds} seconds and was stopped"),
        ));
    }
    if done.over_cap {
        let cap = limits.output >> 20;
        return Err(NotRun::Failed(
            "OSError",
            format!("mem wrote more than {cap} MiB"),
        ));
    }
    Ok(Done {
        // Python's negative return code for a child a signal ended
        code: done
            .code
            .unwrap_or_else(|| done.signal.map_or(-1, |signal| -signal)),
        stdout: text(&done.stdout),
        stderr: text(&done.stderr),
    })
}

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
    /// `args` under `limits`, with the store as working folder and as `MEM_STORE`, whatever `env` holds.
    fn start(
        &self,
        args: &[&str],
        input: Option<&str>,
        limits: &Limits<'_>,
        pause: impl FnMut(Duration),
    ) -> Result<Done, NotRun> {
        let cmd: Vec<String> = std::iter::once(self.exe.to_string_lossy().into_owned())
            .chain(args.iter().map(|each| (*each).to_owned()))
            .collect();
        let mut env = self.env.clone();
        env.insert(
            "MEM_STORE".to_owned(),
            self.store.to_string_lossy().into_owned(),
        );
        let child = Child {
            cmd: &cmd,
            cwd: self.store,
            env: &env,
            input,
        };
        run(&child, limits, &|_| {}, pause)
    }

    /// `mem_child.mem`: `args` is the argv after `mem`.
    ///
    /// # Errors
    /// `KeyboardInterrupt` once an interrupt is pending; `OSError` when the binary cannot start or runs past
    /// [`MEM_LIMIT`].
    pub(crate) fn call(&self, args: &[&str]) -> Result<Done, PyError> {
        self.call_with(args, None)
    }

    /// [`Mem::call`] with `input` on the child's standard input (`mem_child.mem(..., stdin=input)`), the same text on
    /// every retry.
    ///
    /// # Errors
    /// As [`Mem::call`].
    pub(crate) fn call_with(&self, args: &[&str], input: Option<&str>) -> Result<Done, PyError> {
        self.call_unless(args, input, &interrupt::requested, sleep)
    }

    /// [`Mem::call_with`] that no pending interrupt cuts short: a step that has begun and must be completed (the
    /// put-back of the scope guard) or that Python runs in a `finally` (the `mem check` after a backfill session).
    /// The time limit holds.
    ///
    /// # Errors
    /// `OSError` when the binary cannot start or runs past [`MEM_LIMIT`].
    pub(crate) fn call_finishing(
        &self,
        args: &[&str],
        input: Option<&str>,
    ) -> Result<Done, PyError> {
        self.call_unless(args, input, &|| None, sleep)
    }

    /// No child starts once `interrupted` answers, a retry included. It is asked after the child too: Ctrl+C at a
    /// terminal is no failure of the run.
    fn call_unless(
        &self,
        args: &[&str],
        input: Option<&str>,
        interrupted: &dyn Fn() -> Option<i32>,
        pause: impl FnMut(Duration),
    ) -> Result<Done, PyError> {
        let limits = Limits {
            interrupted,
            ..Limits::within(MEM_LIMIT)
        };
        let done = self.start(args, input, &limits, pause);
        if let Some(signal) = interrupted() {
            let error = interrupt::error(signal).to_string();
            return Err(PyError::new("KeyboardInterrupt", error));
        }
        done.map_err(|why| match why {
            NotRun::Interrupted => PyError::new("KeyboardInterrupt", "interrupted"),
            NotRun::Failed(_, message) => PyError::new("OSError", message),
        })
    }

    /// One `mem` call that does not retry, ends within `timeout` and writes at most 1 MiB: the applied verdicts of a
    /// research run.
    ///
    /// # Errors
    /// [`NotRun`].
    pub(crate) fn call_bounded(&self, args: &[&str], timeout: Duration) -> Result<Done, NotRun> {
        let limits = Limits {
            output: 1 << 20,
            retry_busy: false,
            ..Limits::within(timeout)
        };
        self.start(args, None, &limits, sleep)
    }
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
    let cmd = [exe, Path::new("init"), store].map(|each| each.to_string_lossy().into_owned());
    let child = Child {
        cmd: &cmd,
        cwd: Path::new("."),
        env,
        input: None,
    };
    let limits = Limits::within(MEM_LIMIT);
    run(&child, &limits, &|_| {}, sleep).is_ok_and(|done| done.code == 0)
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
    use super::{Done, Limits, Mem, NotRun, ended};
    use mem_core::platform::capture;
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
        let check = || pending.get().then_some(2);
        let pause = |_| {
            pauses.set(pauses.get() + 1);
            pending.set(true);
        };
        let ended = mem.call_unless(&["-c", "exit 6"], None, &check, pause);
        assert_eq!(
            ended.err().map(|error| error.name),
            Some("KeyboardInterrupt")
        );
        assert_eq!(pauses.get(), 1);

        let asked = Cell::new(0);
        let during = || {
            asked.set(asked.get() + 1);
            (asked.get() > 1).then_some(2)
        };
        let ended = mem.call_unless(&["-c", "exit 130"], None, &during, |_| {});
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
        let start = |args: &[&str], time: u64, interrupted: &dyn Fn() -> Option<i32>| {
            let limits = Limits {
                interrupted,
                ..Limits::within(Duration::from_secs(time))
            };
            mem.start(args, None, &limits, |_| {})
        };
        let before = start(&["-c", &touch], 20, &|| Some(2));
        assert!(matches!(before, Err(NotRun::Interrupted)));
        assert!(!marker.exists());

        let asked = Cell::new(0);
        let during = || {
            asked.set(asked.get() + 1);
            (asked.get() > 2).then_some(2)
        };
        let started = Instant::now();
        let cut = start(&["-c", "sleep 30"], 25, &during);
        assert!(matches!(cut, Err(NotRun::Interrupted)));
        assert!(started.elapsed() < Duration::from_secs(20));

        asked.set(0);
        let written = folder.join(format!("mem-child-finishes-{}", std::process::id()));
        let write = format!("sleep 1; touch {}", written.display());
        let done = start(&["-c", &write], 25, &during);
        assert!(done.is_ok() && written.exists(), "a write under way ends");
        std::fs::remove_file(written).expect("removed");
    }

    #[test]
    fn a_call_that_ended_well_as_the_interrupt_came_is_counted_as_done() {
        let captured = |code: Option<i32>, timed_out: bool| capture::Captured {
            stdout: b"written".to_vec(),
            stderr: Vec::new(),
            timed_out,
            over_cap: false,
            code,
            signal: None,
        };
        let limit = Limits::within(Duration::from_secs(1));
        let done = ended(&captured(Some(0), false), &limit, true);
        assert!(matches!(done, Ok(Done { code: 0, .. })));
        for (code, timed_out) in [(Some(130), false), (None, false), (None, true)] {
            let cut = ended(&captured(code, timed_out), &limit, true);
            assert!(matches!(cut, Err(NotRun::Interrupted)), "{code:?}");
        }
    }
}

#[cfg(test)]
mod limit_tests {
    use super::{Mem, NotRun};
    use std::collections::HashMap;
    use std::path::Path;
    use std::process::Command;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    #[cfg(unix)]
    fn parent_of_a_sleeper(marker: &str) -> (&'static str, Vec<String>) {
        let script = format!("sleep 60 & echo $$ $! > '{marker}'; wait");
        ("/bin/sh", vec!["-c".to_owned(), script])
    }

    #[cfg(windows)]
    fn parent_of_a_sleeper(marker: &str) -> (&'static str, Vec<String>) {
        let script = format!(
            "$g = Start-Process ping -ArgumentList '-n','60','127.0.0.1' -PassThru -WindowStyle Hidden; \
             \"$PID $($g.Id)\" | Out-File -Encoding ascii '{marker}'; Start-Sleep 60"
        );
        let args = ["-NoProfile", "-Command", &script];
        ("powershell.exe", args.map(str::to_owned).to_vec())
    }

    #[cfg(unix)]
    fn alive(pid: u32) -> bool {
        let out = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .expect("ps runs");
        // a zombie only waits to be reaped
        let stat = String::from_utf8_lossy(&out.stdout);
        !(stat.trim().is_empty() || stat.trim().starts_with('Z'))
    }

    #[cfg(windows)]
    fn alive(pid: u32) -> bool {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}")])
            .output()
            .expect("tasklist runs");
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    }

    #[test]
    fn a_call_past_its_limit_takes_the_child_and_its_grandchild_with_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let marker = folder.path().join("pids");
        let (program, args) = parent_of_a_sleeper(&marker.to_string_lossy());
        let env: HashMap<String, String> = std::env::vars().collect();
        let mem = Mem {
            exe: Path::new(program),
            store: folder.path(),
            env: &env,
        };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        // long enough for a loaded runner to start the grandchild
        let limit = Duration::from_secs(if cfg!(windows) { 20 } else { 8 });
        let ended = mem.call_bounded(&args, limit);
        let Err(NotRun::Failed("TimeoutExpired", why)) = ended else {
            panic!("not a timeout");
        };
        assert!(why.contains("timed out"), "{why}");
        let pids: Vec<u32> = std::fs::read_to_string(&marker)
            .expect("the child started its grandchild")
            .split_whitespace()
            .map(|pid| pid.parse().expect("a pid"))
            .collect();
        assert_eq!(pids.len(), 2);
        let deadline = Instant::now() + Duration::from_secs(15);
        while pids.iter().any(|pid| alive(*pid)) {
            assert!(Instant::now() < deadline, "{pids:?} outlived the limit");
            sleep(Duration::from_millis(100));
        }
    }
}
