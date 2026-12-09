//! The pieces the settle commands share (`core/jobs.py`): the state folder's status file, the failure of the last
//! runs and the pruning of old run folders. The status file is an ordered JSON object that a rewrite keeps as Python
//! would: every key where it was, a new one at the end.

pub(crate) mod json;

use json::Json;
use mem_core::files::io_error;
use mem_core::platform::{files, safe_io};
use mem_core::py::PyError;
use mem_core::py::json::OnlyPython;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub(crate) const STATUS_NAME: &str = "status.json";
/// A `running` status older than this (seconds) is a run that was killed.
pub(crate) const STALE_RUNNING_SECONDS: f64 = 3600.0;
const PRIVATE_FILE_MODE: u32 = 0o600;

/// `time.time()`.
#[must_use]
pub(crate) fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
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
    use super::stamp;

    #[test]
    fn a_time_python_raises_on_is_not_printed() {
        assert_eq!(stamp(0.0).as_deref(), Some("never"));
        assert_eq!(stamp(1e18), None);
        assert_eq!(stamp(f64::INFINITY), None);
    }
}
