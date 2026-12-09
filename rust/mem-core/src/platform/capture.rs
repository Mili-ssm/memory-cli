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

use super::processes;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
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
    pub timed_out: bool,
    pub code: Option<i32>,
}

enum Wait {
    Exited(Option<i32>),
    TimedOut,
}

struct Reader {
    handle: JoinHandle<()>,
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl Reader {
    /// Reads `source` to its end into a shared buffer; `keep = false` discards what it reads.
    fn start(mut source: impl Read + Send + 'static, keep: bool) -> Self {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&bytes);
        let handle = thread::spawn(move || {
            let mut chunk = [0_u8; 8192];
            while let Ok(read) = source.read(&mut chunk) {
                if read == 0 {
                    break;
                }
                if keep {
                    sink.lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .extend_from_slice(&chunk[..read]);
                }
            }
        });
        Self { handle, bytes }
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
///
/// # Errors
/// The spawn error, or a wait error (the tree is killed and reaped first).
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
    let deadline = clock() + timeout;
    let mut child = processes::spawn_detached(&mut command)?;
    let out = Reader::start(child.stdout.take().expect("piped stdout"), true);
    let err = Reader::start(child.stderr.take().expect("piped stderr"), false);
    if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), stdin) {
        let bytes = bytes.to_vec();
        // a child that exits without reading closes the pipe: the write error is its business, as in `communicate`
        thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
    }
    match wait_all(&mut child, [&out, &err], deadline, clock) {
        Ok(Wait::Exited(code)) => Ok(Captured {
            stdout: out.snapshot(),
            timed_out: false,
            code,
        }),
        Ok(Wait::TimedOut) => Ok(timed_out(&mut child, [&out, &err], clock)),
        Err(error) => {
            kill_and_reap(&mut child);
            Err(error)
        }
    }
}

/// Waits for both pipes to end and the child to exit, or for the deadline.
fn wait_all(
    child: &mut Child,
    readers: [&Reader; 2],
    deadline: Instant,
    clock: &dyn Fn() -> Instant,
) -> io::Result<Wait> {
    loop {
        let piped = readers.iter().all(|reader| reader.handle.is_finished());
        if piped && let Some(status) = child.try_wait()? {
            return Ok(Wait::Exited(status.code()));
        }
        if clock() >= deadline {
            return Ok(Wait::TimedOut);
        }
        thread::sleep(POLL);
    }
}

/// The timeout path: kill the tree, read what is left for `DRAIN`, reap.
fn timed_out(child: &mut Child, readers: [&Reader; 2], clock: &dyn Fn() -> Instant) -> Captured {
    let _ = processes::kill_tree(child, false);
    let drain_end = clock() + DRAIN;
    while !readers.iter().all(|reader| reader.handle.is_finished()) && clock() < drain_end {
        thread::sleep(POLL);
    }
    let code = child.wait().ok().and_then(|status| status.code());
    Captured {
        stdout: readers[0].snapshot(),
        timed_out: true,
        code,
    }
}

/// `kill_and_reap`: for an error that leaves the run.
fn kill_and_reap(child: &mut Child) {
    let _ = processes::kill_tree(child, true);
    let _ = child.wait();
}
