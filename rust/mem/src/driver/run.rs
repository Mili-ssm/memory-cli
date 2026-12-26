//! What one driver run leaves on disk, decided here once for every driver: its settings file, its folder, its status
//! and its logs. The status file is an ordered JSON object that a rewrite keeps as Python would: every key where it
//! was, a new one at the end. The installed plugin and `memory_cli` read it too.

use super::{Step, jobs, os};
use crate::driver::Stop;
use mem_core::files::io_error;
use mem_core::platform::state_file::{self, StateFile};
use mem_core::platform::{files, safe_io};
use mem_core::py::PyError;
use mem_core::py::json::Mode;
use mem_core::py::json::value::{PyValue, parse_value_wide};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The `settings.json` of a session: `entries`, then the hooks off (a session of a driver must not commit or start a
/// run). Readable by the owner only, and put in place whole.
///
/// # Errors
/// The file cannot be written.
pub(crate) fn write_settings(path: &Path, mut entries: Vec<(String, PyValue)>) -> io::Result<()> {
    entries.push(("disableAllHooks".to_owned(), PyValue::Bool(true)));
    let text = PyValue::Dict(entries).dumps(Mode::AsciiSurrogateEscape);
    safe_io::replace_file(path, text.as_bytes(), Some(0o600))
}

/// Whether the settings file at `path` turns the hooks off.
pub(crate) fn hooks_are_off(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .is_some_and(|settings| settings["disableAllHooks"] == true)
}

/// How long a run folder is kept.
pub(crate) const KEEP_SECONDS: f64 = 30.0 * 86400.0;

/// The local time as `YYYYmmdd-HHMMSS`: what the name of a run folder holds.
///
/// # Errors
/// A clock that cannot be formatted.
pub(crate) fn stamp() -> Step<String> {
    jobs::clock("%Y%m%d-%H%M%S")
}

/// `<stamp>-<pid>`: the name of a run.
///
/// # Errors
/// As [`stamp`].
pub(crate) fn run_id() -> Step<String> {
    Ok(format!("{}-{}", stamp()?, std::process::id()))
}

/// The first of `<runs>/<run id>-<suffix>`, `<run id>-2-<suffix>`, ... that does not exist; nothing is made.
///
/// # Errors
/// As [`stamp`].
pub(crate) fn fresh_folder(runs: &Path, suffix: &str) -> Step<PathBuf> {
    let base = run_id()?;
    let mut run = runs.join(format!("{base}-{suffix}"));
    let mut n = 1;
    while run.exists() {
        n += 1;
        run = runs.join(format!("{base}-{n}-{suffix}"));
    }
    Ok(run)
}

/// `<dir>/runs/<YYYYmmdd-HHMMSS>-<pid>`: the run folder, private, made; the runs older than [`KEEP_SECONDS`] are
/// pruned after it.
///
/// # Errors
/// The clock cannot be formatted or the folder cannot be made.
pub(crate) fn open_run_folder(dir: &Path, now: f64) -> Step<PathBuf> {
    let root = dir.join("runs").join(run_id()?);
    files::private_dir(&root).map_err(os(&root))?;
    prune_runs_older(&dir.join("runs"), now, KEEP_SECONDS);
    Ok(root)
}

/// Whether `runs` can be listed when it exists: Python's pruning raises on one that cannot, after the run folder is
/// made and the status written, which this port does not reproduce ([`prune_runs_older`] skips it).
pub(crate) fn runs_listable(runs: &Path) -> bool {
    !runs.is_dir() || fs::read_dir(runs).is_ok()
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

/// A `running` status older than this (seconds) is a run that was killed.
const STALE_RUNNING_SECONDS: f64 = 3600.0;
const PRIVATE_FILE_MODE: u32 = 0o600;
pub(crate) const STATUS_NAME: &str = "status.json";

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

/// Whether a status says `running` for a run that was killed: it started longer ago than a run lasts. A `running`
/// with no start that is a number is one too: every run writes its start.
#[must_use]
pub(crate) fn stale(status: &[(String, PyValue)], now: f64) -> bool {
    field(status, "state") == Some(&PyValue::Str("running".to_owned()))
        && now - jobs::number(field(status, "started")).unwrap_or(0.0) > STALE_RUNNING_SECONDS
}

/// The `failure` of a status, `{at, reason, log}`; `log` is left out of a run that has none to name.
#[must_use]
pub(crate) fn failure_entry(at: PyValue, reason: &str, log: Option<PyValue>) -> PyValue {
    let mut entry = vec![
        ("at".to_owned(), at),
        ("reason".to_owned(), PyValue::Str(reason.to_owned())),
    ];
    entry.extend(log.map(|log| ("log".to_owned(), log)));
    PyValue::Dict(entry)
}

/// `jobs.failure`: the unacknowledged failure of the last runs, an object `{at, reason, log}`.
#[must_use]
pub(crate) fn failure(status: &[(String, PyValue)], now: f64) -> Option<PyValue> {
    if let Some(found @ PyValue::Dict(_)) = field(status, "failure")
        && found.get("reason").is_some_and(PyValue::truthy)
    {
        return Some(found.clone());
    }
    // the failure is dated by the start, so a run that wrote none has no failure to show
    let started = field(status, "started").filter(|value| jobs::number(Some(value)).is_some())?;
    stale(status, now).then(|| {
        let log = field(status, "log")
            .cloned()
            .unwrap_or_else(|| PyValue::Str(String::new()));
        failure_entry(started.clone(), "the run did not finish", Some(log))
    })
}

/// The failure a new run records for the one before it, which was killed; none when a failure is already there.
#[must_use]
pub(crate) fn killed_run(previous: &[(String, PyValue)], now: f64) -> Option<PyValue> {
    if field(previous, "failure").is_some_and(PyValue::truthy) {
        return None;
    }
    failure(previous, now)
}

/// `ack`: the failure line cleared, a stale `running` closed. `keep_null` as in [`save_status`].
///
/// # Errors
/// The status file cannot be read or written.
pub(crate) fn ack(dir: &Path, now: f64, keep_null: bool) -> Step<()> {
    let data = read_status(dir).map_err(PyError::value)?;
    if data.is_empty() {
        return Ok(());
    }
    let mut changes = vec![("failure", PyValue::Null)];
    if stale(&data, now) {
        changes.push(("state", PyValue::Str("failed".to_owned())));
    }
    save_status(dir, changes, keep_null).map(|_| ())
}

/// `line` appended to a log, which is made private.
fn append(path: &Path, line: &str) -> Step<()> {
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, PRIVATE_FILE_MODE);
    let mut file = options.open(path).map_err(os(path))?;
    file.write_all(format!("{line}\n").as_bytes())
        .map_err(os(path))
        .map_err(Stop::from)
}

/// `_file_logger`: one `HH:MM:SS text` line of the log at `path`.
///
/// # Errors
/// The clock cannot be formatted or the file cannot be written.
pub(crate) fn append_timed(path: &Path, text: &str) -> Step<()> {
    append(path, &format!("{} {text}", jobs::clock("%H:%M:%S")?))
}

/// `Job.log`: [`append_timed`] on `log.txt` of the run folder `root`.
///
/// # Errors
/// As [`append_timed`].
pub(crate) fn append_log(root: &Path, text: &str) -> Step<()> {
    append_timed(&root.join("log.txt"), text)
}

/// `jobs.append_log`: `line` as one JSON line of `<dir>/log.jsonl`, the folder private.
///
/// # Errors
/// The folder or the file cannot be written.
pub(crate) fn append_json_line(dir: &Path, line: &PyValue) -> Step<()> {
    files::private_dir(dir).map_err(os(dir))?;
    append(&dir.join("log.jsonl"), &line.dumps(Mode::Utf8))
}

#[cfg(test)]
mod tests {
    use super::{PyValue, STATUS_NAME, read_status, save_status, stale, write_settings};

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
        assert!(super::ack(temp.path(), 0.0, false).is_err());
        assert!(super::ack(temp.path(), 0.0, true).is_err());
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

    #[cfg(unix)]
    #[test]
    fn a_log_is_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let temp = tempfile::tempdir().unwrap();
        super::append_log(temp.path(), "a line").unwrap();
        let mode = std::fs::metadata(temp.path().join("log.txt"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_running_status_without_a_usable_start_is_stale() {
        let running = ("state".to_owned(), PyValue::Str("running".to_owned()));
        for (started, expected) in [
            (None, true),
            (Some(PyValue::Str("x".to_owned())), true),
            (Some(PyValue::Int(1)), true),
            (Some(PyValue::Float(9_000.0)), false),
        ] {
            let mut status = vec![running.clone()];
            status.extend(started.map(|at| ("started".to_owned(), at)));
            assert_eq!(stale(&status, 10_000.0), expected, "{status:?}");
        }
    }

    #[test]
    fn the_settings_turn_the_hooks_off_and_are_private() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        write_settings(&path, vec![("a".to_owned(), PyValue::Bool(false))]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, r#"{"a": false, "disableAllHooks": true}"#);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
