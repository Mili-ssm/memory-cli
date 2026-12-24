//! The state of the background capture (`capture/state.py`), kept outside the store under `<data folder>/capture/`:
//! `sessions/<hash>.json` (how far each session was read), `excluded.json` and `sweep-day.json`. Python and this port
//! read and write the same files. The clock is a parameter.
//!
//! The exclusion registry and the session files fail closed: one that cannot be read is an error, never an empty
//! state.
//!
//! `failure_line` is in `session::status`, beside its only caller.

use crate::files::{io_error, is_link, resolve};
use crate::platform::state_file::{self, StateFile};
use crate::platform::{files, safe_io};
use crate::py::PyError;
use crate::py::json::Mode;
use crate::py::json::value::{PyValue, parse_value_state};
use sha1::Sha1;
use sha2::{Digest as _, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const SWEEP_DAY_NAME: &str = "sweep-day.json";
const EXCLUDED_NAME: &str = "excluded.json";
const PRIVATE_FILE_MODE: u32 = 0o600;

/// The exclusion registry cannot be read or is not one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExclusionRegistryError;

/// What a session file says: the lines already read and the tries of the next window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Session {
    pub offset: u64,
    pub attempts: u64,
}

#[must_use]
pub fn capture_dir(data: &Path) -> PathBuf {
    data.join("capture")
}

/// SHA-256 of the resolved path; `transcript` has its `~` expanded by the caller.
fn transcript_key(transcript: &Path) -> String {
    let resolved = resolve(transcript);
    format!(
        "{:x}",
        Sha256::digest(resolved.to_string_lossy().as_bytes())
    )
}

/// The excluded transcript keys; none when there is no registry.
///
/// # Errors
/// [`ExclusionRegistryError`] for a registry that cannot be read or is not `{"transcripts": [text, ...]}`.
pub fn exclusions(data: &Path) -> Result<BTreeSet<String>, ExclusionRegistryError> {
    let text = match fs::read(capture_dir(data).join(EXCLUDED_NAME)) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| ExclusionRegistryError)?,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(_) => return Err(ExclusionRegistryError),
    };
    let Ok(Some(value @ PyValue::Dict(_))) = parse_value_state(&text) else {
        return Err(ExclusionRegistryError);
    };
    let Some(PyValue::List(items)) = value.get("transcripts") else {
        return Err(ExclusionRegistryError);
    };
    items
        .iter()
        .map(|item| match item {
            PyValue::Str(key) => Ok(key.clone()),
            _ => Err(ExclusionRegistryError),
        })
        .collect()
}

/// # Errors
/// [`ExclusionRegistryError`] as [`exclusions`].
pub fn is_excluded(data: &Path, transcript: &Path) -> Result<bool, ExclusionRegistryError> {
    Ok(exclusions(data)?.contains(&transcript_key(transcript)))
}

fn write_json(path: &Path, pairs: &[(String, PyValue)]) -> Result<(), PyError> {
    let text = PyValue::dumps_pairs(pairs, Mode::Ascii);
    safe_io::replace_file(path, text.as_bytes(), Some(PRIVATE_FILE_MODE))
        .map_err(|error| io_error(path, &error))
}

fn private_dir(path: &Path) -> Result<(), PyError> {
    files::private_dir(path).map_err(|error| io_error(path, &error))
}

/// Add an exclusion while the caller holds the capture lock.
///
/// # Errors
/// An unreadable registry, or one that cannot be written.
pub fn exclude(data: &Path, transcript: &Path) -> Result<(), PyError> {
    let mut values = exclusions(data).map_err(|_| {
        PyError::new(
            "ExclusionRegistryError",
            "capture exclusion registry is unreadable or invalid",
        )
    })?;
    values.insert(transcript_key(transcript));
    let folder = capture_dir(data);
    private_dir(&folder)?;
    let list = values.into_iter().map(PyValue::Str).collect();
    write_json(
        &folder.join(EXCLUDED_NAME),
        &[("transcripts".to_owned(), PyValue::List(list))],
    )
}

/// The state file of one session; the name is a hash, so no session string becomes a file name.
#[must_use]
pub fn session_path(data: &Path, session: &str) -> PathBuf {
    let name = format!("{:.16x}", Sha1::digest(session.as_bytes()));
    capture_dir(data)
        .join("sessions")
        .join(format!("{name}.json"))
}

/// The object in the file, empty for a missing or other JSON.
fn read_json(path: &Path) -> Result<PyValue, String> {
    match state_file::read(path, parse_value_state) {
        StateFile::Value(value @ PyValue::Dict(_)) => Ok(value),
        StateFile::Missing | StateFile::Value(_) => Ok(PyValue::Dict(Vec::new())),
        StateFile::Unusable(why) => {
            // the name alone: the capture log carries no path
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            Err(state_file::refusal(name, &why))
        }
    }
}

/// A stored counter: a non-negative integer (a boolean is not one), else 0.
fn count(value: Option<&PyValue>) -> u64 {
    match value {
        Some(PyValue::Int(n)) => u64::try_from((*n).max(0)).unwrap_or(u64::MAX),
        Some(PyValue::Big(digits)) if !digits.starts_with('-') => u64::MAX,
        _ => 0,
    }
}

/// # Errors
/// The session file cannot be read, with why.
pub fn read_session(data: &Path, session: &str) -> Result<Session, String> {
    let found = read_json(&session_path(data, session))?;
    Ok(Session {
        offset: count(found.get("offset")),
        attempts: count(found.get("attempts")),
    })
}

/// The file's size at its last sweep, `None` when it was never swept.
///
/// # Errors
/// As [`read_session`].
pub fn swept_size(data: &Path, session: &str) -> Result<Option<u64>, String> {
    Ok(
        match read_json(&session_path(data, session))?.get("swept_size") {
            None | Some(PyValue::Null) => None,
            found => Some(count(found)),
        },
    )
}

fn refused(why: String) -> PyError {
    PyError::new("OSError", why)
}

fn session_state(session: &str, state: Session) -> Vec<(String, PyValue)> {
    vec![
        ("session".to_owned(), PyValue::Str(session.to_owned())),
        ("offset".to_owned(), PyValue::Int(state.offset.into())),
        ("attempts".to_owned(), PyValue::Int(state.attempts.into())),
    ]
}

/// # Errors
/// The folder or the file cannot be written, or the file there cannot be read (it is left as it is).
pub fn save_session(data: &Path, session: &str, state: Session, now: f64) -> Result<(), PyError> {
    let path = session_path(data, session);
    private_dir(path.parent().unwrap_or(data))?;
    let mut pairs = session_state(session, state);
    pairs.push(("updated".to_owned(), PyValue::Float(now)));
    // a capture keeps what the last sweep saw
    if let Some(size) = swept_size(data, session).map_err(refused)? {
        pairs.push(("swept_size".to_owned(), PyValue::Int(size.into())));
    }
    write_json(&path, &pairs)
}

/// Remember the file's size at its sweep, next to the offset.
///
/// # Errors
/// As [`save_session`].
pub fn save_swept_size(data: &Path, session: &str, size: u64, now: f64) -> Result<(), PyError> {
    let path = session_path(data, session);
    private_dir(path.parent().unwrap_or(data))?;
    let mut pairs = session_state(session, read_session(data, session).map_err(refused)?);
    pairs.push(("swept_size".to_owned(), PyValue::Int(size.into())));
    pairs.push(("updated".to_owned(), PyValue::Float(now)));
    write_json(&path, &pairs)
}

/// `YYYY-MM-DD` of the UTC day of `now`.
fn utc_day(now: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a second count, far below 2^63"
    )]
    let days = (now / 86_400.0).floor() as i64;
    // civil date from a day count (H. Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `datetime.now(UTC).isoformat(timespec="seconds")` for `now`.
#[must_use]
pub fn utc_stamp(now: f64) -> String {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a second count, far below 2^63"
    )]
    let seconds = (now.floor() as i64).rem_euclid(86_400);
    let (hour, minute, second) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    format!("{}T{hour:02}:{minute:02}:{second:02}+00:00", utc_day(now))
}

/// The sessions swept today.
///
/// # Errors
/// The count cannot be read, with why: the day's cap on paid sweeps is then unknown.
pub fn sweeps_today(data: &Path, now: f64) -> Result<u64, String> {
    let found = read_json(&capture_dir(data).join(SWEEP_DAY_NAME))?;
    Ok(match found.get("day") {
        Some(PyValue::Str(day)) if *day == utc_day(now) => count(found.get("count")),
        _ => 0,
    })
}

/// Count one swept session against today's cap.
///
/// # Errors
/// The folder or the file cannot be written, or the file there cannot be read (it is left as it is).
pub fn note_sweep(data: &Path, now: f64) -> Result<(), PyError> {
    let folder = capture_dir(data);
    private_dir(&folder)?;
    let today = sweeps_today(data, now).map_err(refused)?.saturating_add(1);
    write_json(
        &folder.join(SWEEP_DAY_NAME),
        &[
            ("day".to_owned(), PyValue::Str(utc_day(now))),
            ("count".to_owned(), PyValue::Int(today.into())),
        ],
    )
}

/// Delete run folders beyond the newest `keep` and any older than `max_age_days`.
pub fn prune_runs(runs: &Path, keep: usize, max_age_days: u32, now: f64) {
    let Ok(entries) = fs::read_dir(runs) else {
        return;
    };
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || is_link(&path) {
            continue;
        }
        let Ok(modified) = fs::metadata(&path).and_then(|info| info.modified()) else {
            return;
        };
        let at = modified
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64());
        folders.push((at, path));
    }
    folders.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (index, (at, folder)) in folders.iter().enumerate() {
        if index >= keep || now - at > f64::from(max_age_days) * 86_400.0 {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

#[cfg(test)]
mod tests;
