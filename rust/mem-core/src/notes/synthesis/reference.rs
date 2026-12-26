//! What the synthesis commands share: the reference a call names, the notes a part links and the curation log.

use super::FOLDER;
use super::section::Refused;
use super::sources::{self, State, Target};
use crate::files;
use crate::memories::{Outcome, done};
use std::path::{Path, PathBuf};

const NOTE_FOLDERS: [&str; 3] = ["literature", "knowledge", "research"];

/// `split_ref`: the synthesis handle and the section handle of `s:<h>` or `s:<h>#<section>`.
pub(in crate::notes) fn split_ref(reference: &str) -> (&str, Option<&str>) {
    let name = reference.strip_prefix("s:").unwrap_or(reference);
    match name.split_once('#') {
        Some((handle, section)) => (handle, Some(section).filter(|s| !s.is_empty())),
        None => (name, None),
    }
}

/// The file a link of a part names, as `_target_problem` sees it (`target` is the file part, unquoted, whole: a `#`
/// in it came from `%23` and belongs to the name):
/// where it resolves and whether that is a note of the store. `None` for a target this port cannot resolve as Python does.
pub(in crate::notes) fn target_of(root: &Path, target: &str) -> Option<Target> {
    if target.contains(['\\', '\0']) {
        return None;
    }
    let base = files::resolve(&root.join(FOLDER));
    let resolved = files::resolve(&base.join(target));
    let Ok(inside) = resolved.strip_prefix(files::resolve(root)) else {
        return Some(Target {
            path: resolved,
            state: State::Outside,
        });
    };
    let kind = inside
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str());
    let name = resolved.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let note = kind.is_some_and(|k| NOTE_FOLDERS.contains(&k))
        && name.len() > ".md".len()
        && name.as_bytes().ends_with(b".md") // exactly: `Path.suffix == ".md"`
        && files::is_file(&resolved);
    Some(Target {
        path: resolved,
        state: if note { State::Note } else { State::Missing },
    })
}

/// The file a link of a part names, when `_target_problem` finds none for it: an existing note of the store.
pub(in crate::notes) fn note_path(root: &Path, target: &str) -> Option<PathBuf> {
    target_of(root, target)
        .filter(|found| found.state == State::Note)
        .map(|found| found.path)
}

/// `document.validate_section` for the parts of `root`, as the verdict an edit asks for.
pub(in crate::notes) fn check_in(root: &Path) -> impl Fn(&str) -> Result<(), Refused> {
    move |text| sources::check(text, &|target| target_of(root, target))
}

/// The log, which must be absent or a regular file: Python's append fails otherwise and says it its own way.
pub(in crate::notes) fn log_is_usable(log: &Path) -> bool {
    match std::fs::symlink_metadata(log) {
        Ok(meta) => meta.is_file(),
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// What to say of a log [`log_is_usable`] rejects.
pub(in crate::notes) fn unusable_log(log: &Path) -> String {
    format!(
        "{} is not a regular file; move it away, nothing was written",
        log.display()
    )
}

/// A log that is a link is refused before any write, where Python writes the note and then fails on the log: a
/// store file is a plain file on every system (a link needs privileges on Windows and may point outside the store).
pub(in crate::notes) fn linked_log_refusal(log: &Path, code: i32) -> Option<Outcome> {
    let linked = std::fs::symlink_metadata(log).is_ok_and(|meta| meta.file_type().is_symlink());
    linked.then(|| {
        done(
            String::new(),
            format!(
                "mem: {}: the curation log is a link, not a plain file; replace it with a regular file first, nothing was written\n",
                log.display()
            ),
            code,
        )
    })
}
