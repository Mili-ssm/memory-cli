//! The memory write lock: one lock for every load, apply and write of memory files (`core/write_lock.py`).
//!
//! The rules of the Python module hold: the hold is short (load, apply, write; nothing that can wait runs inside
//! it); it is the innermost lock; a caller that cannot get it within `LOCK_WAIT` exits with `BUSY_EXIT`, and an
//! engine caller that starts a `mem` child retries it with `run_retrying`.
//!
//! Differences: [`held`] takes the state folder from the caller (`files::private_dir` is called on it, as Python
//! does, and no owner or mode check follows, as in Python); [`held_in_state`] resolves it as `jobs.state_dir`
//! does, and re-entrancy is per thread, where Python's is per process (a locked command that calls another one must not
//! wait for itself; Python has one thread of commands).

use super::WINDOWS;
use super::{files, locks};
use crate::config::{self, Env};
use std::cell::Cell;
use std::fmt;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// What a caller says when [`LockError::NoStateFolder`] stops a write.
pub const NO_STATE_FOLDER: &str = "no home folder to keep the write lock in";
pub const LOCK_NAME: &str = "memory-write.lock";
/// Hooks time out at 5-10 s, so a hook call never waits longer than this.
pub const LOCK_WAIT: Duration = Duration::from_secs(2);
/// Not 3, 4 or 5: `corroborate/run.py` reads those.
pub const BUSY_EXIT: i32 = 6;
/// Extra tries of a `mem` child that exited `BUSY_EXIT`.
pub const BUSY_RETRIES: u32 = 2;
/// Pause before each of them.
pub const BUSY_PAUSE: Duration = Duration::from_secs(1);

const POLL: Duration = Duration::from_millis(20);

thread_local! {
    static HELD: Cell<bool> = const { Cell::new(false) };
}

/// The lock of the current thread's `held` call: dropping it releases the lock and clears the re-entrancy flag.
struct Hold(Option<std::fs::File>);

impl Drop for Hold {
    fn drop(&mut self) {
        HELD.set(false);
        if let Some(file) = self.0.take() {
            locks::release(file);
        }
    }
}

/// `BusyError`: the lock stayed held by another process for the whole wait.
#[derive(Debug, Clone, Copy)]
pub struct BusyError {
    pub wait: Duration,
}

impl fmt::Display for BusyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "another mem command is writing memories (waited {} s): run it again",
            self.wait.as_secs_f64()
        )
    }
}

impl std::error::Error for BusyError {}

#[derive(Debug)]
pub enum LockError {
    Busy(BusyError),
    /// Locking failed for a reason other than another holder; the command must not run unlocked.
    Io(io::Error),
    /// No state folder at all: Python's `Path.home()` raises there, so the write is the Python command's to
    /// refuse; this port never writes where Python would not, and the caller defers before any side effect.
    NoStateFolder,
}

/// `_take`: the exclusive lock (dropping it releases it), `Ok(None)` when it stayed busy for `wait`. The outer
/// error is "the lock file cannot be opened" (`_UnusableError`); the inner one a failure to lock, after the
/// handle was closed.
fn take(folder: &Path, wait: Duration) -> Result<io::Result<Option<std::fs::File>>, io::Error> {
    files::private_dir(folder)?;
    let file = locks::open_lock(&folder.join(LOCK_NAME), 0o600)?;
    let deadline = Instant::now() + wait;
    loop {
        match locks::try_lock(&file, false) {
            Ok(()) => return Ok(Ok(Some(file))),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    locks::release(file);
                    return Ok(Ok(None));
                }
                std::thread::sleep(POLL);
            }
            Err(error) => {
                locks::release(file);
                return Ok(Err(error));
            }
        }
    }
}

/// `held`: run `block` holding the write lock whose file lives in `folder`; `Busy` when it stays busy for `wait`
/// (default `LOCK_WAIT`). Re-entrant within a thread. With an unusable state folder the block runs unlocked, as
/// before the lock existed; any other failure to lock is an error instead of running unlocked.
///
/// # Errors
/// `Busy`, or `Io` for a failure to lock.
pub fn held<T>(
    folder: &Path,
    wait: Option<Duration>,
    block: impl FnOnce() -> T,
) -> Result<T, LockError> {
    if HELD.get() {
        return Ok(block());
    }
    let wait = wait.unwrap_or(LOCK_WAIT);
    let file = match take(folder, wait) {
        Err(_unusable) => return Ok(block()),
        Ok(Err(error)) => return Err(LockError::Io(error)),
        Ok(Ok(None)) => return Err(LockError::Busy(BusyError { wait })),
        Ok(Ok(Some(file))) => file,
    };
    // a guard, so a panic in `block` still releases the lock and clears the flag
    let _hold = Hold(Some(file));
    HELD.set(true);
    Ok(block())
}

/// [`held`] with the lock in the state folder `jobs.state_dir` names for `env`.
///
/// # Errors
/// As [`held`], and `NoStateFolder` when there is none (Python raises outside its "unusable folder" handling, so
/// the block is not run).
pub fn held_in_state<T>(
    env: &Env,
    wait: Option<Duration>,
    block: impl FnOnce() -> T,
) -> Result<T, LockError> {
    held_in_state_for(WINDOWS, env, wait, block)
}

fn held_in_state_for<T>(
    windows: bool,
    env: &Env,
    wait: Option<Duration>,
    block: impl FnOnce() -> T,
) -> Result<T, LockError> {
    match config::state_dir_for(windows, env) {
        Some(folder) => held(&folder, wait, block),
        None => Err(LockError::NoStateFolder),
    }
}

/// `exits_busy` / `locked`: run a command (its exit code) under the lock; a busy lock prints the message and
/// answers `BUSY_EXIT`.
///
/// # Errors
/// A failure to lock other than another holder.
pub fn locked(folder: &Path, command: impl FnOnce() -> i32) -> Result<i32, io::Error> {
    match held(folder, None, command) {
        Ok(code) => Ok(code),
        Err(LockError::Busy(busy)) => {
            #[expect(
                clippy::print_stderr,
                reason = "the lock holder's refusal goes to the user, as in Python"
            )]
            {
                eprintln!("mem: {busy}");
            }
            Ok(BUSY_EXIT)
        }
        Err(LockError::Io(error)) => Err(error),
        Err(LockError::NoStateFolder) => Err(io::Error::other(NO_STATE_FOLDER)),
    }
}

/// `run_retrying`: `run()` (a `mem` child; `None` when it could not start), again after `pause` while its exit is
/// `BUSY_EXIT`, at most `BUSY_RETRIES` more times. A result still busy goes to `note` and is returned: the caller
/// counts it as a failure of this pass, never as a refusal or a skip of the memory.
pub fn run_retrying<T>(
    mut run: impl FnMut() -> Option<T>,
    exit_of: impl Fn(&T) -> i32,
    mut note: impl FnMut(&str),
    mut sleep: impl FnMut(Duration),
) -> Option<T> {
    let mut done = run();
    for attempt in 1..=BUSY_RETRIES {
        match &done {
            Some(result) if exit_of(result) == BUSY_EXIT => {}
            _ => return done,
        }
        note(&format!(
            "mem busy (exit {BUSY_EXIT}): retry {attempt} of {BUSY_RETRIES}"
        ));
        sleep(BUSY_PAUSE);
        done = run();
    }
    if done
        .as_ref()
        .is_some_and(|result| exit_of(result) == BUSY_EXIT)
    {
        note(&format!(
            "mem busy (exit {BUSY_EXIT}) after {BUSY_RETRIES} retries: the write lock stayed held"
        ));
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn retried(codes: &[i32]) -> (Option<i32>, Vec<String>, usize) {
        let mut calls = 0;
        let mut notes = Vec::new();
        let done = run_retrying(
            || {
                calls += 1;
                Some(codes[calls.min(codes.len()) - 1])
            },
            |code| *code,
            |text| notes.push(text.to_owned()),
            |_| {},
        );
        (done, notes, calls)
    }

    #[test]
    fn test_a_busy_lock_exits_with_its_own_code() {
        let dir = tempfile::tempdir().unwrap();
        let outer = take(dir.path(), Duration::from_secs(1))
            .unwrap()
            .unwrap()
            .unwrap();
        // another handle (this thread holds none through `held`) finds it busy for the whole wait
        let wait = Duration::from_millis(100);
        let busy = held(dir.path(), Some(wait), || 0);
        assert!(matches!(busy, Err(LockError::Busy(BusyError { wait: w })) if w == wait));
        assert_eq!(BUSY_EXIT, 6);
        let message = BusyError { wait }.to_string();
        assert!(
            message.contains("another mem command is writing memories"),
            "{message}"
        );
        locks::release(outer);
        assert_eq!(held(dir.path(), Some(wait), || 0).unwrap(), 0);
    }

    #[test]
    fn test_the_lock_is_reentrant_in_a_thread_and_released_after() {
        let dir = tempfile::tempdir().unwrap();
        let inner = held(dir.path(), None, || {
            held(dir.path(), Some(Duration::ZERO), || 7).unwrap()
        });
        assert_eq!(inner.unwrap(), 7);
        assert!(!locks::is_held(&dir.path().join(LOCK_NAME)));
    }

    #[test]
    fn test_with_no_usable_state_folder_the_block_runs_unlocked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "x").unwrap();
        let ran = held(&file.join("state"), None, || 1).unwrap();
        assert_eq!(ran, 1);
    }

    #[test]
    fn test_with_no_state_folder_at_all_the_block_does_not_run() {
        // Windows with no variable that names a home: `Path.home()` raises in Python
        let mut ran = false;
        let refused = held_in_state_for(true, &Env::default(), None, || ran = true);
        assert!(matches!(refused, Err(LockError::NoStateFolder)));
        assert!(!ran, "nothing may be written where Python would crash");
    }

    #[test]
    fn test_a_missing_state_folder_is_made_private_and_locked() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let seen = held(&state, None, || locks::is_held(&state.join(LOCK_NAME))).unwrap();
        assert!(seen, "the lock file was made and held");
    }

    #[test]
    fn test_a_panic_in_the_block_releases_the_lock_and_the_flag() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_path_buf();
        let crashed = std::panic::catch_unwind(|| held(&folder, None, || panic!("boom")));
        assert!(crashed.is_err());
        assert!(!HELD.get());
        assert!(!locks::is_held(&dir.path().join(LOCK_NAME)));
        // a second call on this thread takes the lock for real, not as a re-entry
        assert!(
            held(dir.path(), None, || locks::is_held(
                &dir.path().join(LOCK_NAME)
            ))
            .unwrap()
        );
    }

    #[test]
    fn test_a_child_that_was_busy_is_run_again_and_its_second_answer_counts() {
        let (done, notes, calls) = retried(&[6, 0]);
        assert_eq!((done, calls), (Some(0), 2));
        assert_eq!(notes, ["mem busy (exit 6): retry 1 of 2"]);
    }

    #[test]
    fn test_a_child_still_busy_after_the_retries_is_reported() {
        let (done, notes, calls) = retried(&[6]);
        assert_eq!((done, calls), (Some(6), 1 + BUSY_RETRIES as usize));
        assert!(notes.last().unwrap().contains("after 2 retries"));
    }

    #[test]
    fn test_another_exit_code_is_never_retried() {
        let (done, notes, calls) = retried(&[3]);
        assert_eq!((done, calls), (Some(3), 1));
        assert_eq!(notes, Vec::<String>::new());
    }

    #[test]
    fn test_a_child_that_could_not_start_is_not_retried() {
        let mut calls = 0;
        let done: Option<i32> = run_retrying(
            || {
                calls += 1;
                None
            },
            |c| *c,
            |_| {},
            |_| {},
        );
        assert_eq!((done, calls), (None, 1));
    }
}
