//! The pieces the background commands share (`core/jobs.py`): the clock, the run lock and the values a status holds.

use super::{Step, os};
use crate::driver::Stop;
use mem_core::config::local_time;
use mem_core::platform::file_journal::take_run_lock;
use mem_core::platform::files;
use mem_core::py::PyError;
use mem_core::py::json::Mode;
use mem_core::py::json::value::PyValue;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub(crate) const LOCK_NAME: &str = "run.lock";
const FAILURE_CAP: usize = 150;

/// `uuid.uuid4().hex`: 32 lowercase hexadecimal digits from the system's randomness.
pub(crate) fn new_group() -> Step<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| PyError::new("OSError", "no randomness for a group id"))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

/// `time.time()`.
#[must_use]
pub(crate) fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

/// `time.strftime(format)`: the local time now.
///
/// # Errors
/// `OverflowError` for a clock Python cannot format.
pub(crate) fn clock(format: &str) -> Step<String> {
    local_time(now(), format)
        .ok_or_else(|| {
            PyError::new(
                "OverflowError",
                "timestamp out of range for platform time_t",
            )
        })
        .map_err(Stop::from)
}

/// `f"{type}: {exc}"[:150]`: a failure text as the status keeps it, shortened to its first [`FAILURE_CAP`] characters.
#[must_use]
pub(crate) fn truncate_failure(text: &str) -> String {
    text.chars().take(FAILURE_CAP).collect()
}

/// `json.dumps(value)` as the job files are written: ASCII, the stand-in of an invalid byte as the lone surrogate
/// Python holds.
#[must_use]
pub(crate) fn dumps(value: &PyValue) -> String {
    value.dumps(Mode::AsciiSurrogateEscape)
}

/// A number the way Python subtracts it: an int, a float or a bool.
#[must_use]
pub(crate) fn number(value: Option<&PyValue>) -> Option<f64> {
    match value? {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a second count or a cost: far below 2^53"
        )]
        PyValue::Int(n) => Some(*n as f64),
        PyValue::Float(f) => Some(*f),
        PyValue::Bool(flag) => Some(f64::from(u8::from(*flag))),
        PyValue::Big(digits) => digits.parse().ok(),
        _ => None,
    }
}

/// `jobs.stamp`: the local `YYYY-MM-DD HH:MM` of a time, `never` for none.
///
/// `None` for a time Python raises on (out of range) or this port does not format.
#[must_use]
pub(crate) fn stamp(seconds: f64) -> Option<String> {
    if seconds == 0.0 {
        return Some("never".to_owned());
    }
    mem_core::config::local_time(seconds, "%Y-%m-%d %H:%M")
}

/// The run lock of a state folder, unlocked when it goes out of scope. Closing the file is not enough: the lock would
/// stay taken while a child another thread is starting still has the handle.
#[derive(Debug)]
pub(crate) struct RunLock(File);

impl Drop for RunLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// `jobs.take_run_lock(dir)`: the lock of a state folder; `None` when another run holds it.
///
/// # Errors
/// The folder or the lock file cannot be made.
pub(crate) fn take_lock(dir: &Path) -> Step<Option<RunLock>> {
    Ok(take_run_lock(dir)?.map(RunLock))
}

/// Whether [`take_lock`] can succeed where nothing is made yet: the nearest folder that exists accepts writes and
/// no `run.lock` there is a link or refuses a read-write open. Python's failure there is a traceback.
pub(crate) fn lock_possible(dir: &Path) -> bool {
    let Some(base) = dir.ancestors().find(|folder| folder.exists()) else {
        return false;
    };
    if !base.is_dir() || !files::can_write(base) {
        return false;
    }
    let lock = dir.join(LOCK_NAME);
    match fs::symlink_metadata(&lock) {
        Err(_) => true,
        Ok(info) => {
            !info.is_symlink()
                && info.is_file()
                && fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&lock)
                    .is_ok()
        }
    }
}

/// `Job.log`: one `HH:MM:SS line` line appended to `log.txt` of the run folder `root`.
///
/// # Errors
/// The clock cannot be formatted or the file cannot be written.
pub(crate) fn append_log(root: &Path, line: &str) -> Step<()> {
    let path = root.join("log.txt");
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path).map_err(os(&path))?;
    file.write_all(format!("{} {line}\n", clock("%H:%M:%S")?).as_bytes())
        .map_err(os(&path))
        .map_err(Stop::from)
}

/// `jobs.append_log`: `line` as one JSON line of `<dir>/log.jsonl` (private folder, file mode 0600).
///
/// # Errors
/// The folder or the file cannot be written.
pub(crate) fn append_json_line(dir: &Path, line: &PyValue) -> Step<()> {
    files::private_dir(dir).map_err(os(dir))?;
    let path = dir.join("log.jsonl");
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path).map_err(os(&path))?;
    file.write_all(format!("{}\n", line.dumps(Mode::Utf8)).as_bytes())
        .map_err(os(&path))
        .map_err(Stop::from)
}

#[cfg(test)]
mod tests {
    use super::{lock_possible, stamp};

    #[test]
    fn a_time_python_raises_on_is_not_printed() {
        assert_eq!(stamp(0.0).as_deref(), Some("never"));
        assert_eq!(stamp(1e18), None);
        assert_eq!(stamp(f64::INFINITY), None);
    }

    #[test]
    fn a_run_lock_needs_a_writable_place_and_no_link() {
        let temp = tempfile::tempdir().unwrap();
        assert!(
            lock_possible(&temp.path().join("a/b/state")),
            "folders that do not exist yet are fine: nothing is made here"
        );
        let file = temp.path().join("plain");
        std::fs::write(&file, "x").unwrap();
        assert!(!lock_possible(&file.join("state")), "a file is no folder");
        #[cfg(unix)]
        {
            let dir = temp.path().join("state");
            std::fs::create_dir(&dir).unwrap();
            std::os::unix::fs::symlink(&file, dir.join("run.lock")).unwrap();
            assert!(!lock_possible(&dir), "a link as the lock is refused");
        }
    }
}
