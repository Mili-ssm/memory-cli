//! The bytes an import writes and how it writes them (`sources._import_payloads`, `_import_apply`, `_import_run`):
//! the copied files, the curation log lines for the files it replaces, the appended topics; a dry run does the same
//! on a scratch copy of the store.

use super::plan::Plan;
use crate::memories::{Outcome, defer_unported, group_line};
use crate::notes::{Problem, Stop, apply_index, check};
use crate::platform::file_journal::{Change, FileJournal};
use crate::platform::safe_io::{self, refuse_symlink_chain};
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
            Err(_) => return defer_unported("a store file that cannot be read"),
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
        Ok(meta) if meta.is_file() => {
            fs::read(&log).or_else(|_| defer_unported("a curation log that cannot be read"))?
        }
        Ok(_) => return defer_unported("a curation log Python cannot append to"),
    };
    if !current.is_empty() && !current.ends_with(b"\n") {
        current.push(b'\n');
    }
    let Some(group) = group() else {
        return defer_unported("no random id for the log group");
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
            return defer_unported("a store path that is not text");
        };
        current.extend_from_slice(
            group_line(&now, "import", (&handle, &group), (&before, &after)).as_bytes(),
        );
    }
    Ok(Some(current))
}

/// `_import_topics_bytes`.
fn topics_bytes(root: &Path, text: &str) -> Result<Vec<u8>, Outcome> {
    let path = root.join("topics.yaml");
    let current = refuse_symlink_chain(root, &path)
        .ok()
        .and_then(|()| fs::read(&path).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|held| !held.contains('\r'));
    let Some(current) = current else {
        return defer_unported("a topics.yaml this port does not append to");
    };
    let separator = if current.ends_with('\n') || current.is_empty() {
        ""
    } else {
        "\n"
    };
    Ok(format!("{current}{separator}{text}").into_bytes())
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
            return defer_unported("a link that appeared during the import");
        }
        let Ok(data) = fs::read(&source) else {
            return defer_unported("a source file that cannot be read");
        };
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
                .or_else(|_| defer_unported("a store file the journal cannot read"))
        })
        .collect()
}

/// `shutil.copytree(store, scratch, ignore=ignore_patterns(".*"))`; a link is followed and a special file handed over.
fn copy_store(from: &Path, to: &Path) -> Result<(), Outcome> {
    let copied = (|| -> Result<bool, std::io::Error> {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let meta = fs::metadata(entry.path())?;
            let target = to.join(entry.file_name());
            if meta.is_dir() {
                if copy_store(&entry.path(), &target).is_err() {
                    return Ok(false);
                }
            } else if meta.is_file() {
                fs::copy(entry.path(), &target)?;
            } else {
                return Ok(false);
            }
        }
        Ok(true)
    })();
    match copied {
        Ok(true) => Ok(()),
        _ => defer_unported("a store this port cannot copy as Python does"),
    }
}

/// The problems `check` finds after the plan is applied to a scratch copy of the store (a dry run, and the
/// decision of a real one: nothing is written to the store when the copy cannot be judged).
pub(super) fn scratch_problems(plan: &Plan, parent: &Path) -> Result<Vec<Problem>, Outcome> {
    let Ok(dir) = tempfile::tempdir_in(parent) else {
        return defer_unported("a scratch folder this port cannot make");
    };
    let scratch = dir.path().join("store");
    copy_store(&plan.dest, &scratch)?;
    let planned = payloads(plan, &scratch, None)?;
    if write_all(&scratch, &planned).is_err() {
        return defer_unported("a copy that fails in the scratch store");
    }
    judged(&scratch)
}

/// `apply_index` then `check` of the store at `root`; a store this port does not judge is handed over.
pub(super) fn judged(root: &Path) -> Result<Vec<Problem>, Outcome> {
    match apply_index(root).map(|_| ()).and_then(|()| check(root)) {
        Ok(problems) => Ok(problems),
        Err(Stop::Message(_) | Stop::Unsupported) => {
            defer_unported("a store this port does not judge once the notes are imported")
        }
    }
}
