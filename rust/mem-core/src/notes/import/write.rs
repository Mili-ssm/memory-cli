//! The bytes an import writes and how it writes them (`sources._import_payloads`, `_import_apply`, `_import_run`):
//! the copied files, the curation log lines for the files it replaces, the appended topics; a dry run does the same
//! on a scratch copy of the store.

use super::failed;
use super::plan::Plan;
use crate::memories::{Outcome, group_line};
use crate::notes::{Problem, Stop, apply_index, check};
use crate::platform::file_journal::{Change, FileJournal};
use crate::platform::safe_io::{self, refuse_symlink_chain};
use crate::py;
use crate::usage;
use std::fs;
use std::path::{Path, PathBuf};

use crate::platform::store_write::CURATION_LOG;

/// The files an import writes, in Python's order: the copies, the curation log, the topics.
pub(super) type Payloads = Vec<(PathBuf, Vec<u8>)>;

/// `_import_log_bytes`: the log with one entry per replaced file (its text before, the digest after), or `None`
/// when no file is replaced.
fn log_bytes(
    root: &Path,
    planned: &Payloads,
    group: &dyn Fn() -> Option<String>,
) -> Result<Option<Vec<u8>>, Outcome> {
    let mut changes = Vec::new();
    for (path, replacement) in planned {
        let before = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(cannot_read(path, &error)),
        };
        let Ok(before) = String::from_utf8(before) else {
            continue;
        };
        changes.push((
            path,
            before,
            crate::platform::file_journal::sha256_hex(replacement),
        ));
    }
    if changes.is_empty() {
        return Ok(None);
    }
    let log = root.join(CURATION_LOG);
    let mut current = match fs::symlink_metadata(&log) {
        Err(_) => Vec::new(),
        Ok(meta) if meta.is_file() => fs::read(&log).map_err(|error| cannot_read(&log, &error))?,
        Ok(_) => {
            return Err(failed(&format!(
                "{} is not a regular file; move it away",
                log.display()
            )));
        }
    };
    if !current.is_empty() && !current.ends_with(b"\n") {
        current.push(b'\n');
    }
    let Some(group) = group() else {
        return Err(failed("no source of randomness"));
    };
    // Python stamps the log with the real clock, whatever the test pin says
    let now = usage::utc_now();
    for (path, before, after) in changes {
        let handle = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .map(|rel| rel.replace(std::path::MAIN_SEPARATOR, "/"));
        let Some(handle) = handle else {
            return Err(failed(&format!(
                "{} is not a path in UTF-8",
                path.display()
            )));
        };
        current.extend_from_slice(
            group_line(&now, "import", (&handle, &group), (&before, &after)).as_bytes(),
        );
    }
    Ok(Some(current))
}

/// `_import_topics_bytes`: the store's text, its line ends as Python reads them, then the new lines.
fn topics_bytes(root: &Path, text: &str) -> Result<Vec<u8>, Outcome> {
    let path = root.join("topics.yaml");
    refuse_symlink_chain(root, &path)
        .map_err(|_| failed("topics.yaml of the store is a link or under one"))?;
    let bytes = fs::read(&path).map_err(|error| cannot_read(&path, &error))?;
    let current = String::from_utf8(bytes)
        .map_err(|_| failed("topics.yaml of the store is not valid UTF-8"))?;
    let current = py::universal_newlines(&current);
    let separator = if current.ends_with('\n') || current.is_empty() {
        ""
    } else {
        "\n"
    };
    Ok(format!("{current}{separator}{text}").into_bytes())
}

fn cannot_read(path: &Path, error: &std::io::Error) -> Outcome {
    failed(&format!("cannot read {}: {error}", path.display()))
}

/// `_import_payloads` for the store at `root`; `log` is a real run (it copies `.sources` and logs what it replaces).
pub(super) fn payloads(
    plan: &Plan,
    root: &Path,
    log: Option<&dyn Fn() -> Option<String>>,
) -> Result<Payloads, Outcome> {
    let mut planned: Payloads = Vec::new();
    for rel in &plan.todo {
        if rel.starts_with(".sources/") && log.is_none() {
            continue;
        }
        let (target, source) = (root.join(rel), plan.src.join(rel));
        if refuse_symlink_chain(root, &target).is_err()
            || refuse_symlink_chain(&plan.src, &source).is_err()
        {
            return Err(failed(&format!(
                "a link appeared on the way to {rel} during the import"
            )));
        }
        let data = fs::read(&source).map_err(|error| cannot_read(&source, &error))?;
        planned.push((target, data));
    }
    if let Some(log) = log
        && let Some(history) = log_bytes(root, &planned, log)?
    {
        planned.push((root.join(CURATION_LOG), history));
    }
    if !plan.topics.text.is_empty() {
        planned.push((
            root.join("topics.yaml"),
            topics_bytes(root, &plan.topics.text)?,
        ));
    }
    Ok(planned)
}

/// Writes every payload, parent folders first, one file after the other.
pub(super) fn write_all(root: &Path, planned: &Payloads) -> std::io::Result<()> {
    for (target, bytes) in planned {
        if refuse_symlink_chain(root, target).is_err() {
            return Err(std::io::Error::other("a link on the way"));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        safe_io::replace_file(target, bytes, None)?;
    }
    Ok(())
}

/// What a journal needs of a payload: the file's bytes now and after.
pub(super) fn changes(journal: &FileJournal, planned: &Payloads) -> Result<Vec<Change>, Outcome> {
    planned
        .iter()
        .map(|(path, after)| {
            journal
                .read_original(path)
                .map(|original| Change {
                    path: path.clone(),
                    original,
                    after: Some(after.clone()),
                })
                .map_err(|error| failed(&error.message))
        })
        .collect()
}

/// `shutil.copytree(store, scratch, ignore=ignore_patterns(".*"))`; a link is followed, a special file refused.
fn copy_store(from: &Path, to: &Path) -> Result<(), String> {
    let cannot =
        |path: &Path, error: std::io::Error| format!("cannot copy {}: {error}", path.display());
    fs::create_dir_all(to).map_err(|error| cannot(to, error))?;
    for entry in fs::read_dir(from).map_err(|error| cannot(from, error))? {
        let entry = entry.map_err(|error| cannot(from, error))?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = fs::metadata(&path).map_err(|error| cannot(&path, error))?;
        let target = to.join(entry.file_name());
        if meta.is_dir() {
            copy_store(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target).map_err(|error| cannot(&path, error))?;
        } else {
            return Err(format!("{} is not a regular file", path.display()));
        }
    }
    Ok(())
}

/// The problems `check` finds after the plan is applied to a scratch copy of the store (a dry run, and the
/// decision of a real one: nothing is written to the store when the copy cannot be judged).
pub(super) fn scratch_problems(plan: &Plan, parent: &Path) -> Result<Vec<Problem>, Outcome> {
    let dir = tempfile::tempdir_in(parent).map_err(|error| {
        failed(&format!(
            "cannot make a scratch folder in {}: {error}",
            parent.display()
        ))
    })?;
    let scratch = dir.path().join("store");
    copy_store(&plan.dest, &scratch).map_err(|why| failed(&why))?;
    let planned = payloads(plan, &scratch, None)?;
    write_all(&scratch, &planned).map_err(|error| failed(&error.to_string()))?;
    judged(&scratch).map_err(|why| failed(&why))
}

/// `apply_index` then `check` of the store at `root`, or why it cannot be judged.
pub(super) fn judged(root: &Path) -> Result<Vec<Problem>, String> {
    match apply_index(root).map(|_| ()).and_then(|()| check(root)) {
        Ok(problems) => Ok(problems),
        Err(Stop::Message(message)) => Err(message),
        Err(Stop::Unsupported) => Err(
            "the store would hold a note or synthesis that cannot be indexed or checked; run mem check"
                .to_owned(),
        ),
    }
}
