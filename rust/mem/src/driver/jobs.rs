//! The pieces the settle commands share (`core/jobs.py`): the state folder's status file, the failure of the last
//! runs and the pruning of old run folders. The status file is an ordered JSON object that a rewrite keeps as Python
//! would: every key where it was, a new one at the end.

use super::{Step, os};
use crate::driver::Stop;
use mem_core::config::local_time;
use mem_core::files::io_error;
use mem_core::platform::file_journal::take_run_lock;
use mem_core::platform::state_file::{self, StateFile};
use mem_core::platform::{files, safe_io};
use mem_core::py::PyError;
use mem_core::py::json::Mode;
use mem_core::py::json::value::{PyValue, parse_value_wide};
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub(crate) const STATUS_NAME: &str = "status.json";
/// A `running` status older than this (seconds) is a run that was killed.
pub(crate) const STALE_RUNNING_SECONDS: f64 = 3600.0;
const PRIVATE_FILE_MODE: u32 = 0o600;
pub(crate) const LOCK_NAME: &str = "run.lock";
/// How long a run folder is kept.
pub(crate) const KEEP_SECONDS: f64 = 30.0 * 86400.0;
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

/// The object in the status file, empty for a missing file or other JSON.
///
/// # Errors
/// Why the file cannot be used, with its path: it cannot be read, is no JSON, or holds what this model does not (a
/// lone surrogate, nesting past the bound, a number that is not finite).
pub(crate) fn read_status(dir: &Path) -> Result<Vec<(String, PyValue)>, String> {
    let path = dir.join(STATUS_NAME);
    let why = match state_file::read(&path, parse_value_wide) {
        StateFile::Value(found) if non_finite(&found) => "a number that is not finite".to_owned(),
        StateFile::Value(PyValue::Dict(pairs)) => return Ok(pairs),
        StateFile::Missing | StateFile::Value(_) => return Ok(Vec::new()),
        StateFile::Unusable(why) => why,
    };
    Err(state_file::refusal(path.display(), &why))
}

/// Whether `value` holds `NaN` or an infinity: Python reads and compares them, this port leaves such a status to it.
fn non_finite(value: &PyValue) -> bool {
    match value {
        PyValue::Float(f) => !f.is_finite(),
        PyValue::List(items) => items.iter().any(non_finite),
        PyValue::Dict(pairs) => pairs.iter().any(|(_, item)| non_finite(item)),
        _ => false,
    }
}

/// `{**status, key: value}`: the key keeps its place, a new one goes last.
pub(crate) fn set(status: &mut Vec<(String, PyValue)>, key: &str, value: PyValue) {
    match status.iter_mut().find(|(name, _)| name == key) {
        Some(slot) => slot.1 = value,
        None => status.push((key.to_owned(), value)),
    }
}

/// `json.dumps(value)` as the job files are written: ASCII, the stand-in of an invalid byte as the lone surrogate
/// Python holds.
#[must_use]
pub(crate) fn dumps(value: &PyValue) -> String {
    value.dumps(Mode::AsciiSurrogateEscape)
}

/// `save_status`: the status file with `changes` merged in; returns the data written. `keep_null` keeps a `failure`
/// that is `null` in the file (settle's, `State.save_status`); without it the key is dropped (`core/jobs.py`, for
/// capture and corroborate).
///
/// # Errors
/// The folder or the file cannot be written, or the file there cannot be used (it is left as it is).
pub(crate) fn save_status(
    dir: &Path,
    changes: Vec<(&str, PyValue)>,
    keep_null: bool,
) -> Step<Vec<(String, PyValue)>> {
    files::private_dir(dir).map_err(|error| io_error(dir, &error))?;
    let mut data = read_status(dir).map_err(PyError::value)?;
    for (key, value) in changes {
        set(&mut data, key, value);
    }
    if !keep_null {
        data.retain(|(key, value)| key != "failure" || *value != PyValue::Null);
    }
    let path = dir.join(STATUS_NAME);
    let text = PyValue::dumps_pairs(&data, Mode::AsciiSurrogateEscape);
    safe_io::replace_file(&path, text.as_bytes(), Some(PRIVATE_FILE_MODE))
        .map_err(|error| io_error(&path, &error))?;
    Ok(data)
}

fn field<'a>(status: &'a [(String, PyValue)], key: &str) -> Option<&'a PyValue> {
    status.iter().find(|(name, _)| name == key).map(|(_, v)| v)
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

/// `jobs.failure`: the unacknowledged failure of the last runs, an object `{at, reason, log}`.
#[must_use]
pub(crate) fn failure(status: &[(String, PyValue)], now: f64) -> Option<PyValue> {
    if let Some(found @ PyValue::Dict(_)) = field(status, "failure")
        && found.get("reason").is_some_and(PyValue::truthy)
    {
        return Some(found.clone());
    }
    let started = field(status, "started")?;
    let seconds = number(Some(started)).filter(|_| !matches!(started, PyValue::Str(_)))?;
    (field(status, "state") == Some(&PyValue::Str("running".to_owned()))
        && now - seconds > STALE_RUNNING_SECONDS)
        .then(|| {
            PyValue::Dict(vec![
                ("at".to_owned(), started.clone()),
                (
                    "reason".to_owned(),
                    PyValue::Str("the run did not finish".to_owned()),
                ),
                (
                    "log".to_owned(),
                    field(status, "log")
                        .cloned()
                        .unwrap_or_else(|| PyValue::Str(String::new())),
                ),
            ])
        })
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

/// `jobs.prune_runs_older`: the entries of `runs` last modified more than `keep_seconds` before `now` are removed;
/// no folder is made. `shutil.rmtree(ignore_errors=True)` leaves a file or a link where it stands.
pub(crate) fn prune_runs_older(runs: &Path, now: f64, keep_seconds: f64) {
    prune_named_older(runs, now, keep_seconds, |_| true);
}

/// [`prune_runs_older`] for a folder that holds other things too: only the entries `named` accepts.
pub(crate) fn prune_named_older(
    runs: &Path,
    now: f64,
    keep_seconds: f64,
    named: impl Fn(&str) -> bool,
) {
    let Ok(entries) = fs::read_dir(runs) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(&named) {
            continue;
        }
        let path = entry.path();
        let Ok(modified) = fs::metadata(&path).and_then(|info| info.modified()) else {
            continue;
        };
        let Ok(since_epoch) = modified.duration_since(UNIX_EPOCH) else {
            continue;
        };
        let linked = fs::symlink_metadata(&path).is_ok_and(|info| info.is_symlink());
        if now - since_epoch.as_secs_f64() > keep_seconds && path.is_dir() && !linked {
            let _ = fs::remove_dir_all(&path);
        }
    }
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

/// Whether `runs` can be listed when it exists: Python's pruning raises on one that cannot, after the run folder is
/// made and the status written, which this port does not reproduce ([`prune_runs_older`] skips it).
pub(crate) fn runs_listable(runs: &Path) -> bool {
    !runs.is_dir() || fs::read_dir(runs).is_ok()
}

/// `<dir>/runs/<YYYYmmdd-HHMMSS>-<pid>`: the run folder, private, made; the runs older than [`KEEP_SECONDS`] are
/// pruned after it.
///
/// # Errors
/// The clock cannot be formatted or the folder cannot be made.
pub(crate) fn open_run_folder(dir: &Path, now: f64) -> Step<PathBuf> {
    let root = dir.join("runs").join(format!(
        "{}-{}",
        clock("%Y%m%d-%H%M%S")?,
        std::process::id()
    ));
    files::private_dir(&root).map_err(os(&root))?;
    prune_runs_older(&dir.join("runs"), now, KEEP_SECONDS);
    Ok(root)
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

/// `jobs.ack`: as [`ack_state`] for a job whose status drops the `failure` key.
///
/// # Errors
/// The status file cannot be read or written.
pub(crate) fn ack(dir: &Path, now: f64) -> Step<()> {
    let data = read_status(dir).map_err(PyError::value)?;
    if data.is_empty() {
        return Ok(());
    }
    let started = field(&data, "started").filter(|value| !matches!(value, PyValue::Str(_)));
    let stale = field(&data, "state") == Some(&PyValue::Str("running".to_owned()))
        && number(started).is_some_and(|at| now - at > STALE_RUNNING_SECONDS);
    let mut changes = vec![("failure", PyValue::Null)];
    if stale {
        changes.push(("state", PyValue::Str("failed".to_owned())));
    }
    save_status(dir, changes, false).map(|_| ())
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

/// `jobs.ack_state`: the failure line cleared (`failure: null` stays in the file), a stale `running` closed.
///
/// # Errors
/// The status file cannot be read or written.
pub(crate) fn ack_state(dir: &Path, now: f64) -> Step<()> {
    let data = read_status(dir).map_err(PyError::value)?;
    if data.is_empty() {
        return Ok(());
    }
    let probe: Vec<(String, PyValue)> = ["state", "started"]
        .into_iter()
        .map(|key| {
            (
                key.to_owned(),
                field(&data, key).cloned().unwrap_or(PyValue::Null),
            )
        })
        .collect();
    let mut changes = vec![("failure", PyValue::Null)];
    if failure(&probe, now).is_some() {
        changes.push(("state", PyValue::Str("failed".to_owned())));
    }
    save_status(dir, changes, true).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{PyValue, STATUS_NAME, lock_possible, read_status, save_status, stamp};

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

    #[test]
    fn a_null_failure_is_kept_for_settle_and_dropped_for_capture() {
        let temp = tempfile::tempdir().unwrap();
        for (keep, expected) in [
            (true, r#"{"failure": null, "state": "ok"}"#),
            (false, r#"{"state": "ok"}"#),
        ] {
            save_status(temp.path(), vec![("failure", PyValue::Null)], keep).unwrap();
            save_status(
                temp.path(),
                vec![("state", PyValue::Str("ok".into()))],
                keep,
            )
            .unwrap();
            let written = std::fs::read_to_string(temp.path().join(STATUS_NAME)).unwrap();
            assert_eq!(written, expected);
            std::fs::remove_file(temp.path().join(STATUS_NAME)).unwrap();
        }
    }

    #[test]
    fn a_status_that_cannot_be_read_is_neither_overwritten_nor_acknowledged() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(STATUS_NAME);
        std::fs::create_dir(&path).unwrap();
        assert!(read_status(temp.path()).unwrap_err().contains(STATUS_NAME));
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, "{").unwrap();
        assert!(save_status(temp.path(), vec![("state", PyValue::Null)], true).is_err());
        assert!(super::ack(temp.path(), 0.0).is_err());
        assert!(super::ack_state(temp.path(), 0.0).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    }

    #[test]
    fn a_status_with_a_number_that_is_not_finite_is_left_to_python() {
        let temp = tempfile::tempdir().unwrap();
        for text in [
            r#"{"started": NaN}"#,
            r#"{"a": [1e400]}"#,
            r#"{"cost": -Infinity}"#,
        ] {
            std::fs::write(temp.path().join(STATUS_NAME), text).unwrap();
            assert!(read_status(temp.path()).is_err(), "{text}");
        }
        std::fs::write(temp.path().join(STATUS_NAME), r#"{"cost": 1.5}"#).unwrap();
        assert_eq!(read_status(temp.path()).unwrap().len(), 1);
    }
}
