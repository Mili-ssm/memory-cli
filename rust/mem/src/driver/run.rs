//! What one driver run leaves on disk, decided here once for every driver: its settings file, its folder, its status
//! and its logs.

use super::{Step, jobs, os};
use mem_core::platform::{files, safe_io};
use mem_core::py::json::Mode;
use mem_core::py::json::value::PyValue;
use std::fs;
use std::io;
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

#[cfg(test)]
mod tests {
    use super::{PyValue, write_settings};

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
