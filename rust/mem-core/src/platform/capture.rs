//! One detached child run to completion with its output captured (`core/headless.py` `run_raw`, the process half).
//!
//! The child leads its own process group (`processes::spawn_detached`), so Ctrl+C no longer reaches it: every way
//! out of `run_captured` kills its tree and reaps it. Standard output and error are drained concurrently by
//! threads, and the optional stdin bytes are written by a third, so a full pipe never blocks the child. On a
//! timeout the tree is killed, the output is read for `DRAIN` more, and the partial bytes come back with
//! `timed_out`. The clock and the timeout are parameters.

#![expect(
    clippy::implicit_hasher,
    reason = "a `HashMap` with the default hasher is what callers hold; a generic hasher would only add noise"
)]

use super::{interrupt, processes};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// After a timeout, how long the killed child's output is read once more (`DRAIN_SECONDS`).
pub const DRAIN: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(5);

/// The bytes a child wrote to stdout and how it ended; `code` is `None` when a signal ended it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub stdout: Vec<u8>,
    /// What the child wrote to standard error (the Codex runner only asks whether there was any).
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    /// A pipe passed its cap (`Caps`): the tree was killed and the bytes read up to the cap come back.
    pub over_cap: bool,
    pub code: Option<i32>,
    /// The signal that ended the child (Unix; Python shows it as a negative return code).
    pub signal: Option<i32>,
}

/// The most bytes kept of each pipe; a child that writes more is killed (`run_captured_capped`).
#[derive(Debug, Clone, Copy)]
pub struct Caps {
    pub stdout: usize,
    pub stderr: usize,
}

enum Wait {
    Exited(ExitStatus),
    TimedOut,
    OverCap,
}

struct Reader {
    handle: JoinHandle<()>,
    bytes: Arc<Mutex<Vec<u8>>>,
    over: Arc<AtomicBool>,
}

impl Reader {
    /// Reads `source` to its end into a shared buffer; `keep = false` discards what it reads.
    #[cfg(test)]
    fn start(source: impl Read + Send + 'static, keep: bool) -> Self {
        Self::bounded(source, keep, usize::MAX)
    }

    /// As `start`, but a pipe that holds more than `cap` bytes keeps the first `cap`, sets the flag and is closed.
    fn bounded(mut source: impl Read + Send + 'static, keep: bool, cap: usize) -> Self {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&bytes);
        let over = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&over);
        let handle = thread::spawn(move || {
            let mut chunk = [0_u8; 8192];
            loop {
                let read = match source.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => read,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                };
                if keep {
                    let mut held = sink
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let room = cap.saturating_sub(held.len());
                    held.extend_from_slice(&chunk[..read.min(room)]);
                    if read > room {
                        flag.store(true, Ordering::SeqCst);
                        break;
                    }
                }
            }
        });
        Self {
            handle,
            bytes,
            over,
        }
    }

    fn over_cap(&self) -> bool {
        self.over.load(Ordering::SeqCst)
    }

    fn snapshot(&self) -> Vec<u8> {
        self.bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// Runs `cmd` in `cwd` with exactly `env`, `stdin` on its standard input (none: closed), and returns what it wrote.
/// A timeout kills the whole tree, drains for `DRAIN` and reaps; the bytes read so far come back with `timed_out`.
/// An interrupt (`platform::interrupt`) kills the tree, reaps, and comes out as an error `interrupt::of` recognizes.
///
/// `clock` is monotonic: one that never advances never times out (the wait ends with the child); the drain after a
/// kill is bounded by its poll count as well.
///
/// # Errors
/// The interrupt error, the spawn error, a failed kill after a timeout (the child is reaped first, as Python's `finally`), or a wait error (the tree is killed and reaped first).
///
/// # Panics
/// Never: the pipes it takes were requested piped.
pub fn run_captured(
    cmd: &[String],
    cwd: &Path,
    env: &HashMap<String, String>,
    stdin: Option<&[u8]>,
    timeout: Duration,
    clock: &dyn Fn() -> Instant,
) -> io::Result<Captured> {
    let unbounded = Caps {
        stdout: usize::MAX,
        stderr: usize::MAX,
    };
    run_captured_capped(cmd, cwd, env, stdin, timeout, clock, unbounded)
}

/// `run_captured` that kills the tree as soon as standard output passes `caps.stdout` bytes or standard error
/// passes `caps.stderr` (`Captured::over_cap`), so a child cannot fill the memory.
///
/// # Errors
/// As `run_captured`.
///
/// # Panics
/// Never: the pipes it takes were requested piped.
pub fn run_captured_capped(
    cmd: &[String],
    cwd: &Path,
    env: &HashMap<String, String>,
    stdin: Option<&[u8]>,
    timeout: Duration,
    clock: &dyn Fn() -> Instant,
    caps: Caps,
) -> io::Result<Captured> {
    run_captured_capped_until(
        cmd,
        cwd,
        env,
        stdin,
        timeout,
        clock,
        caps,
        &interrupt::requested,
    )
}

/// [`run_captured_capped`] with the interrupt source named: `interrupted` is read before the start and at every poll.
///
/// # Errors
/// As [`run_captured_capped`].
///
/// # Panics
/// Never: the pipes it takes were requested piped.
#[expect(
    clippy::too_many_arguments,
    reason = "run_captured_capped plus the interrupt source"
)]
pub fn run_captured_capped_until(
    cmd: &[String],
    cwd: &Path,
    env: &HashMap<String, String>,
    stdin: Option<&[u8]>,
    timeout: Duration,
    clock: &dyn Fn() -> Instant,
    caps: Caps,
    interrupted: &dyn Fn() -> Option<i32>,
) -> io::Result<Captured> {
    let Some((program, args)) = cmd.split_first() else {
        return Err(io::Error::other("an empty command"));
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(signal) = interrupted() {
        return Err(interrupt::error(signal)); // no new child once an interrupt is pending
    }
    let deadline = clock() + timeout;
    let mut child = processes::spawn_detached(&mut command)?;
    let out = Reader::bounded(
        child.stdout.take().expect("piped stdout"),
        true,
        caps.stdout,
    );
    let err = Reader::bounded(
        child.stderr.take().expect("piped stderr"),
        true,
        caps.stderr,
    );
    if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), stdin) {
        let bytes = bytes.to_vec();
        // a child that exits without reading closes the pipe: the write error is its business, as in `communicate`
        thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
    }
    match wait_all(&mut child, [&out, &err], deadline, clock, interrupted) {
        Ok(Wait::Exited(status)) => Ok(Captured {
            stdout: out.snapshot(),
            stderr: err.snapshot(),
            timed_out: false,
            over_cap: out.over_cap() || err.over_cap(),
            code: status.code(),
            signal: signal_of(status),
        }),
        Ok(Wait::TimedOut) => timed_out(&mut child, [&out, &err], clock, false),
        Ok(Wait::OverCap) => timed_out(&mut child, [&out, &err], clock, true),
        Err(error) => {
            kill_and_reap(&mut child);
            Err(error)
        }
    }
}

#[cfg(unix)]
fn signal_of(status: ExitStatus) -> Option<i32> {
    std::os::unix::process::ExitStatusExt::signal(&status)
}

#[cfg(not(unix))]
fn signal_of(_: ExitStatus) -> Option<i32> {
    None
}

/// Waits for both pipes to end and the child to exit, or for the deadline. `interrupted` is read at every poll: a
/// signal makes it an `interrupt::error`, and the caller kills the tree and reaps (Python's `except BaseException`).
fn wait_all(
    child: &mut Child,
    readers: [&Reader; 2],
    deadline: Instant,
    clock: &dyn Fn() -> Instant,
    interrupted: &dyn Fn() -> Option<i32>,
) -> io::Result<Wait> {
    loop {
        if let Some(signal) = interrupted() {
            return Err(interrupt::error(signal));
        }
        if readers.iter().any(|reader| reader.over_cap()) {
            return Ok(Wait::OverCap);
        }
        let piped = readers.iter().all(|reader| reader.handle.is_finished());
        if piped && let Some(status) = child.try_wait()? {
            return Ok(Wait::Exited(status));
        }
        if clock() >= deadline {
            return Ok(Wait::TimedOut);
        }
        thread::sleep(POLL);
    }
}

/// The timeout path: kill the tree, read what is left for `DRAIN`, reap. As in Python, a kill that fails skips the
/// drain, the child is reaped, and the error comes out after.
fn timed_out(
    child: &mut Child,
    readers: [&Reader; 2],
    clock: &dyn Fn() -> Instant,
    over_cap: bool,
) -> io::Result<Captured> {
    let killed = processes::kill_tree(child, false);
    let drained = drain_after(killed, || drain(readers, clock));
    let status = child.wait().ok();
    drained?;
    Ok(Captured {
        stdout: readers[0].snapshot(),
        stderr: readers[1].snapshot(),
        timed_out: !over_cap,
        over_cap,
        code: status.and_then(|status| status.code()),
        signal: status.and_then(signal_of),
    })
}

/// Runs `drain` only when the kill worked; the kill's error is returned either way.
fn drain_after(killed: io::Result<()>, drain: impl FnOnce()) -> io::Result<()> {
    killed?;
    drain();
    Ok(())
}

/// Waits until both readers end or `DRAIN` passes on `clock`. Bounded by the number of polls too, so a clock that
/// never advances cannot hold it.
fn drain(readers: [&Reader; 2], clock: &dyn Fn() -> Instant) {
    let end = clock() + DRAIN;
    let polls = DRAIN.as_millis() / POLL.as_millis();
    for _ in 0..polls {
        if readers.iter().all(|reader| reader.handle.is_finished()) || clock() >= end {
            return;
        }
        thread::sleep(POLL);
    }
}

/// `kill_and_reap`: for an error that leaves the run.
fn kill_and_reap(child: &mut Child) {
    let _ = processes::kill_tree(child, true);
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_failed_kill_skips_the_drain_and_returns_its_error() {
        let drained = Cell::new(false);
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let error = drain_after(Err(denied), || drained.set(true)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!drained.get());
        drain_after(Ok(()), || drained.set(true)).unwrap();
        assert!(drained.get());
    }

    /// Yields `Interrupted` once, then its data, then the end.
    struct Flaky(Vec<io::Result<Vec<u8>>>);

    impl Read for Flaky {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Ok(0);
            }
            self.0.remove(0).map(|data| {
                buf[..data.len()].copy_from_slice(&data);
                data.len()
            })
        }
    }

    #[test]
    fn an_interrupted_read_is_retried() {
        let source = Flaky(vec![
            Err(io::ErrorKind::Interrupted.into()),
            Ok(b"ab".to_vec()),
            Err(io::ErrorKind::Interrupted.into()),
            Ok(b"cd".to_vec()),
        ]);
        let reader = Reader::start(source, true);
        let Reader { handle, bytes, .. } = reader;
        handle.join().unwrap();
        assert_eq!(*bytes.lock().unwrap(), b"abcd");
    }

    /// Blocks until its sender is dropped.
    struct Blocked(std::sync::mpsc::Receiver<()>);

    impl Read for Blocked {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }

    #[test]
    fn a_clock_that_never_advances_cannot_hold_the_drain() {
        let (hold, receiver) = std::sync::mpsc::channel();
        let stuck = Reader::start(Blocked(receiver), true);
        let done = Reader::start(io::empty(), true);
        let now = Instant::now();
        let started = Instant::now();
        drain([&stuck, &done], &move || now);
        // The poll count ends the wait (about `DRAIN` on an idle machine); a loaded CI runner oversleeps each poll
        // (8 s seen on macOS), so the bound only proves the wait ends instead of hanging on the frozen clock.
        assert!(started.elapsed() < DRAIN * 30);
        drop(hold);
        stuck.handle.join().unwrap();
    }

    /// A pending interrupt ends the wait at the first poll with an error `interrupt::of` reads; the child is the
    /// caller's to kill (`run_captured` does). The flag is a parameter: no test signals the process.
    #[cfg(unix)]
    #[test]
    fn an_interrupt_ends_the_wait_with_its_signal() {
        let mut command = Command::new("sleep");
        command
            .arg("30")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = processes::spawn_detached(&mut command).unwrap();
        let out = Reader::start(child.stdout.take().unwrap(), true);
        let err = Reader::start(child.stderr.take().unwrap(), true);
        let started = Instant::now();
        let ended = wait_all(
            &mut child,
            [&out, &err],
            Instant::now() + Duration::from_secs(60),
            &Instant::now,
            &|| Some(2),
        );
        let error = ended.err().expect("the wait must fail");
        assert_eq!(interrupt::of(&error), Some(2));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(
            child.try_wait().unwrap().is_none(),
            "still the caller's to kill"
        );
        kill_and_reap(&mut child);
        assert!(child.try_wait().unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn no_interrupt_leaves_the_wait_to_the_child() {
        let mut command = Command::new("true");
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = processes::spawn_detached(&mut command).unwrap();
        let out = Reader::start(child.stdout.take().unwrap(), true);
        let err = Reader::start(child.stderr.take().unwrap(), true);
        let ended = wait_all(
            &mut child,
            [&out, &err],
            Instant::now() + Duration::from_secs(60),
            &Instant::now,
            &|| None,
        );
        assert!(matches!(ended, Ok(Wait::Exited(status)) if status.success()));
    }
}
