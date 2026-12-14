//! The project records a `triage reject` unlinks: those whose `general` names the lesson, in every counted project
//! (`commands/memory/pairs.py::_linked_project_records`, `corroborate/decide.py::counted_projects`).
//!
//! Python refuses, naming what it could not read, before it changes anything when a registry, a folder or a record
//! that may name the lesson cannot be read, and logs a warning for a linked project whose folder is out of reach.
//! None of these is worded here: each is the [`Outcome::Defer`] of the call, as is a place whose temporary-folder
//! test (`under_temp`) depends on what Python's `tempfile.gettempdir()` would find.

use crate::config::Env;
use crate::files::{self, MAX_FILE_BYTES};
use crate::memories::locations::Locations;
use crate::memories::{Memory, Outcome, Scope, defer_unported, load_memories};
use crate::platform::files::can_write;
use crate::platform::modes::has_mode;
use crate::platform::safe_io::read_bounded;
use std::path::{Path, PathBuf};

/// A counted project and its memory folder.
struct Counted {
    project: PathBuf,
    folder: PathBuf,
}

/// `under_temp`: whether a project path lies in a temporary folder, so it is not counted as a project.
///
/// `/tmp` and `/var/tmp` are roots whatever `gettempdir()` says. Another root is the answer of `gettempdir()`: the first
/// of `TMPDIR`, `TEMP`, `TMP`, `/tmp`, … where it can create a file. When `/tmp` is open to everyone (mode 1777) and
/// writable, that answer is one of the named folders or `/tmp`, so a path under none of them is not under it either; a
/// path under a named folder, a relative name, or any other `/tmp` is left to Python.
fn under_temp(env: &Env, path: &Path) -> Result<bool, Outcome> {
    if env.get("MEM_COUNT_TEMP_PROJECTS") == Some("1") {
        return Ok(false);
    }
    if cfg!(not(unix)) {
        return defer_unported("a temporary folder Python looks for on this system");
    }
    let here = files::resolve(path);
    let roots = ["/tmp", "/var/tmp"].map(|root| files::resolve(Path::new(root)));
    if roots.iter().any(|root| here.starts_with(root)) {
        return Ok(true);
    }
    // `gettempdir()` takes /tmp only where it can create a file there (a full disk is not foreseen)
    if !roots[0].is_dir() || !has_mode(&roots[0], 0o777).unwrap_or(false) || !can_write(&roots[0]) {
        return defer_unported("a temporary folder Python looks for by its own rules");
    }
    let named = ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(|name| env.get(name).filter(|value| !value.is_empty()));
    for value in named {
        let folder = Path::new(value);
        if !folder.is_absolute() || here.starts_with(files::resolve(folder)) {
            return defer_unported("a temporary folder Python looks for by its own rules");
        }
    }
    Ok(false)
}

/// `counted_projects` with each project's memory folder: registered paths that exist, hold a memory folder and are
/// not under a temporary folder, one per folder (the first path in order), sorted as pathlib sorts them.
fn counted(env: &Env, locations: &Locations) -> Result<Vec<Counted>, Outcome> {
    let Ok(registry) = locations.registry() else {
        return defer_unported("a registry of projects Python words itself");
    };
    let mut paths: Vec<&Path> = Vec::new();
    for entry in registry {
        let raw = entry.path.as_path();
        if raw.as_os_str().is_empty() {
            continue; // `isinstance(raw, str) and raw`
        }
        // `Path(raw)` is the text in its own normal form, which sorts and compares as this path does
        if files::path_text(raw).as_deref() != raw.to_str() {
            return defer_unported("a registered path pathlib prints differently");
        }
        paths.push(raw);
    }
    paths.sort();
    paths.dedup();
    let mut found: Vec<(PathBuf, Counted)> = Vec::new();
    for path in paths {
        if !files::is_dir(path) || under_temp(env, path)? {
            continue;
        }
        let Ok(folder) = locations.memory_folder(path) else {
            return defer_unported("a project folder Python resolves with side effects or skips");
        };
        if !files::is_dir(&folder) {
            continue;
        }
        let key = files::resolve(&folder);
        if found.iter().all(|(known, _)| *known != key) {
            found.push((
                key,
                Counted {
                    project: path.to_path_buf(),
                    folder,
                },
            ));
        }
    }
    let mut counted: Vec<Counted> = found.into_iter().map(|(_, one)| one).collect();
    counted.sort_by(|a, b| a.project.cmp(&b.project));
    if cfg!(windows) && counted.len() > 1 {
        return defer_unported("an order of paths pathlib folds by case");
    }
    Ok(counted)
}

/// A record that failed to parse and whose text holds the handle may name it in `general`: Python then refuses, so
/// the call is left to it. The text is read as Python reads it for that look (bounded, lossy, empty when unreadable).
fn may_name(record: &Memory, handle: &str) -> bool {
    let Some(path) = record.path.as_deref() else {
        return false;
    };
    read_bounded(path, MAX_FILE_BYTES, false)
        .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(handle))
}

/// `_linked_in_folder`: the records of one folder whose `general` is `handle`.
fn in_folder(folder: &Path, handle: &str) -> Result<Vec<Memory>, Outcome> {
    if std::fs::read_dir(folder).is_err() {
        return defer_unported("a project memory folder that cannot be listed");
    }
    let mut found = Vec::new();
    for record in load_memories(folder, Scope::Project) {
        if record.error.is_none() {
            if record.general.as_deref() == Some(handle) {
                found.push(record);
            }
        } else if may_name(&record, handle) {
            return defer_unported(
                "a project record that may name the lesson but cannot be parsed",
            );
        }
    }
    Ok(found)
}

/// `_linked_project_records`: every project record, in every counted project, whose `general` names `handle`.
pub(super) fn linked(env: &Env, sandboxed: bool, handle: &str) -> Result<Vec<Memory>, Outcome> {
    let Ok(locations) = Locations::new(env, sandboxed) else {
        return defer_unported("a store path Python resolves differently");
    };
    let mut found = Vec::new();
    for project in counted(env, &locations)? {
        found.extend(in_folder(&project.folder, handle)?);
    }
    Ok(found)
}

#[cfg(all(test, unix))]
mod tests {
    use super::under_temp;
    use crate::config::Env;

    #[test]
    fn a_folder_in_tmp_is_not_counted_unless_the_tests_say_so() {
        let Ok(folder) = tempfile::tempdir_in("/tmp") else {
            return;
        };
        let plain = Env::from_pairs([("HOME", "/h")]);
        assert!(matches!(under_temp(&plain, folder.path()), Ok(true)));
        let counted = Env::from_pairs([("MEM_COUNT_TEMP_PROJECTS", "1")]);
        assert!(matches!(under_temp(&counted, folder.path()), Ok(false)));
    }

    #[test]
    fn a_path_under_a_named_temporary_folder_is_left_to_python() {
        let named = Env::from_pairs([("TMPDIR", "/usr")]);
        // `gettempdir()` may answer /usr or /tmp: only Python can say
        assert!(under_temp(&named, std::path::Path::new("/usr/share")).is_err());
        let relative = Env::from_pairs([("TMP", "scratch")]);
        assert!(under_temp(&relative, std::path::Path::new("/usr")).is_err());
    }

    #[test]
    fn a_path_under_no_candidate_folder_is_counted_when_tmp_is_open_to_everyone() {
        if !super::has_mode(std::path::Path::new("/tmp"), 0o777).unwrap_or(false) {
            return;
        }
        let named = Env::from_pairs([("TMPDIR", "/somewhere"), ("TEMP", "/elsewhere")]);
        assert!(matches!(
            under_temp(&named, std::path::Path::new("/usr")),
            Ok(false)
        ));
    }
}
