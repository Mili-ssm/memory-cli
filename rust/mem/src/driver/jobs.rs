//! The pieces the settle commands share (`core/jobs.py`): the state folder's status file, the failure of the last
//! runs and the pruning of old run folders. The status file is an ordered JSON object that a rewrite keeps as Python
//! would: every key where it was, a new one at the end.

pub(crate) mod json;

use super::{Step, os};
use json::Json;
use mem_core::config::local_time;
use mem_core::files::io_error;
use mem_core::platform::file_journal::take_run_lock;
use mem_core::platform::{files, safe_io};
use mem_core::py::PyError;
use mem_core::py::json::OnlyPython;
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
    local_time(now(), format).ok_or_else(|| {
        PyError::new(
            "OverflowError",
            "timestamp out of range for platform time_t",
        )
    })
}

/// `f"{type}: {exc}"[:150]`: a failure text as the status keeps it.
#[must_use]
pub(crate) fn cut(text: &str) -> String {
    text.chars().take(FAILURE_CAP).collect()
}

/// `jobs.read_json(dir / STATUS_NAME)`: the object in the file, empty for a missing, unreadable or other file.
///
/// # Errors
/// [`OnlyPython`] for a text Python reads and this reader does not.
pub(crate) fn read_status(dir: &Path) -> Result<Vec<(String, Json)>, OnlyPython> {
    let Some(text) = fs::read(dir.join(STATUS_NAME))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Ok(Vec::new());
    };
    Ok(match json::parse(&text)? {
        Some(Json::Obj(pairs)) => pairs,
        _ => Vec::new(),
    })
}

/// `{**status, key: value}`: the key keeps its place, a new one goes last.
pub(crate) fn set(status: &mut Vec<(String, Json)>, key: &str, value: Json) {
    match status.iter_mut().find(|(name, _)| name == key) {
        Some(slot) => slot.1 = value,
        None => status.push((key.to_owned(), value)),
    }
}

/// `State.save_status`: the status file with `changes` merged in; returns the data written.
///
/// # Errors
/// The folder or the file cannot be written.
pub(crate) fn save_status(
    dir: &Path,
    changes: Vec<(&str, Json)>,
) -> Result<Vec<(String, Json)>, PyError> {
    files::private_dir(dir).map_err(|error| io_error(dir, &error))?;
    // the same read as the run's first one succeeded; a text that turned unreadable since reads as no status
    let mut data = read_status(dir).unwrap_or_default();
    for (key, value) in changes {
        set(&mut data, key, value);
    }
    let path = dir.join(STATUS_NAME);
    let text = Json::Obj(data.clone()).dumps();
    safe_io::replace_file(&path, text.as_bytes(), Some(PRIVATE_FILE_MODE))
        .map_err(|error| io_error(&path, &error))?;
    Ok(data)
}

fn field<'a>(status: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    status.iter().find(|(name, _)| name == key).map(|(_, v)| v)
}

/// A number the way Python subtracts it: an int, a float or a bool.
#[must_use]
pub(crate) fn number(value: Option<&Json>) -> Option<f64> {
    match value? {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a second count or a cost: far below 2^53"
        )]
        Json::Int(n) => Some(*n as f64),
        Json::Float(f) => Some(*f),
        Json::Bool(flag) => Some(f64::from(u8::from(*flag))),
        Json::Big(digits) => digits.parse().ok(),
        _ => None,
    }
}

/// `jobs.failure`: the unacknowledged failure of the last runs, an object `{at, reason, log}`.
#[must_use]
pub(crate) fn failure(status: &[(String, Json)], now: f64) -> Option<Json> {
    if let Some(found @ Json::Obj(_)) = field(status, "failure")
        && found.get("reason").is_some_and(Json::truthy)
    {
        return Some(found.clone());
    }
    let started = field(status, "started")?;
    let seconds = number(Some(started)).filter(|_| !matches!(started, Json::Str(_)))?;
    (field(status, "state") == Some(&Json::Str("running".to_owned()))
        && now - seconds > STALE_RUNNING_SECONDS)
        .then(|| {
            Json::Obj(vec![
                ("at".to_owned(), started.clone()),
                (
                    "reason".to_owned(),
                    Json::Str("the run did not finish".to_owned()),
                ),
                (
                    "log".to_owned(),
                    field(status, "log")
                        .cloned()
                        .unwrap_or_else(|| Json::Str(String::new())),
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
    let Ok(entries) = fs::read_dir(runs) else {
        return;
    };
    for entry in entries.flatten() {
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

/// `jobs.take_run_lock(dir)`: the lock of a state folder; `None` when another run holds it.
///
/// # Errors
/// The folder or the lock file cannot be made.
pub(crate) fn take_lock(dir: &Path) -> Result<Option<File>, PyError> {
    take_run_lock(dir)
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
}

/// `jobs.ack_state`: the failure line cleared (`failure: null` stays in the file), a stale `running` closed.
///
/// # Errors
/// The status file cannot be written.
pub(crate) fn ack_state(dir: &Path, now: f64) -> Result<(), PyError> {
    let data = read_status(dir).unwrap_or_default();
    if data.is_empty() {
        return Ok(());
    }
    let probe: Vec<(String, Json)> = ["state", "started"]
        .into_iter()
        .map(|key| {
            (
                key.to_owned(),
                field(&data, key).cloned().unwrap_or(Json::Null),
            )
        })
        .collect();
    let mut changes = vec![("failure", Json::Null)];
    if failure(&probe, now).is_some() {
        changes.push(("state", Json::Str("failed".to_owned())));
    }
    save_status(dir, changes).map(|_| ())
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
