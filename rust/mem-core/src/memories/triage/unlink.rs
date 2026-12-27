//! The project records a `triage reject` unlinks: those whose `general` names the lesson, in every counted project
//! (`commands/memory/pairs.py::_linked_project_records`, `corroborate/decide.py::counted_projects`).
//!
//! What cannot be read, a registry, a folder or a record that may name the lesson, is refused by name before
//! anything changes.

use crate::config::Env;
use crate::files::{self, MAX_FILE_BYTES};
use crate::memories::command::refuse;
use crate::memories::locations::Locations;
use crate::memories::{Memory, Outcome, Scope, load_memories};
use crate::platform::safe_io::read_bounded;
use std::path::{Path, PathBuf};

/// A counted project and its memory folder.
struct Counted {
    project: PathBuf,
    folder: PathBuf,
}

/// `records.under_temp`: `path` is in a temporary folder, `/tmp`, `/var/tmp` or one that `TMPDIR`, `TEMP` or `TMP`
/// names; never with `MEM_COUNT_TEMP_PROJECTS=1` (the tests run under one).
fn under_temp(env: &Env, path: &Path) -> bool {
    if env.get("MEM_COUNT_TEMP_PROJECTS") == Some("1") {
        return false;
    }
    let named = ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(|name| env.get(name))
        .filter(|value| Path::new(value).is_absolute());
    let here = files::resolve(path);
    ["/tmp", "/var/tmp"]
        .into_iter()
        .chain(named)
        .any(|root| here.starts_with(files::resolve(Path::new(root))))
}

/// The refusal for a project record `reject` cannot look for: nothing was changed yet.
fn stopped(why: &str) -> Outcome {
    refuse(&format!(
        "reject stopped while looking for the project records that name it: {why}; no change was made"
    ))
}

/// `counted_projects` with each project's memory folder: registered paths that exist, hold a memory folder and are
/// not under a temporary folder, one per folder (the first path in order), sorted as pathlib sorts them.
fn counted(env: &Env, locations: &Locations) -> Result<Vec<Counted>, Outcome> {
    let Ok(registry) = locations.registry() else {
        return Err(stopped("the registry of projects cannot be read"));
    };
    let mut paths: Vec<&Path> = Vec::new();
    for entry in registry {
        let raw = entry.path.as_path();
        if raw.as_os_str().is_empty() {
            continue; // `isinstance(raw, str) and raw`
        }
        paths.push(raw);
    }
    paths.sort();
    paths.dedup();
    let mut found: Vec<(PathBuf, Counted)> = Vec::new();
    for path in paths {
        if !files::is_dir(path) || under_temp(env, path) {
            continue;
        }
        let Ok(folder) = locations.memory_folder(path) else {
            let why = format!("the memory folder of {} cannot be resolved", path.display());
            return Err(stopped(&why));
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
    Ok(counted)
}

/// A record that failed to parse and whose text holds the handle may name it in `general`: the call then refuses. The text is read as Python reads it for that look (bounded, lossy, empty when unreadable).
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
        let why = format!("{} cannot be read: it cannot be listed", folder.display());
        return Err(stopped(&why));
    }
    let mut found = Vec::new();
    for record in load_memories(folder, Scope::Project) {
        if record.error.is_none() {
            if record.general.as_deref() == Some(handle) {
                found.push(record);
            }
        } else if may_name(&record, handle) {
            let path = record.path.as_deref().unwrap_or(folder);
            let why = format!(
                "{} may name it and cannot be read ({})",
                path.display(),
                record.error.as_deref().unwrap_or_default()
            );
            return Err(stopped(&why));
        }
    }
    Ok(found)
}

/// `_linked_project_records`: every project record, in every counted project, whose `general` names `handle`.
pub(super) fn linked(env: &Env, sandboxed: bool, handle: &str) -> Result<Vec<Memory>, Outcome> {
    let Ok(locations) = Locations::new(env, sandboxed) else {
        return Err(stopped("the store path cannot be resolved"));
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
    use std::path::Path;

    #[test]
    fn a_folder_in_a_temporary_folder_is_not_counted_unless_the_tests_say_so() {
        let plain = Env::from_pairs([("HOME", "/h")]);
        assert!(under_temp(&plain, Path::new("/tmp/x")));
        let named = Env::from_pairs([("TMPDIR", "/usr")]);
        assert!(under_temp(&named, Path::new("/usr/share")));
        assert!(!under_temp(&plain, Path::new("/usr/share")));
        let counted = Env::from_pairs([("MEM_COUNT_TEMP_PROJECTS", "1")]);
        assert!(!under_temp(&counted, Path::new("/tmp/x")));
    }
}
