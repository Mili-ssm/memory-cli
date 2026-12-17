//! What `mem note confirm | dispute | edit` share (`commands/edit.py` `_note_locate`, `_note_snapshot`,
//! `_commit_note_edit`): the note the call names, as it was read, and the write of its new text through the undo
//! log.
//!
//! The decisions come first. The write follows Python's order (the undo entry, the note, the index, the entries of
//! the listings the index changed); a failure puts the note, the listings and the log back as they were and hands
//! the call to Python, which words the error.

use super::Note;
use super::discover::{note_files, read_note};
use super::index::render_pending;
use super::rename::{Held, listings_of, log_entries};
use super::resolve::{Resolved, ambiguous_text, resolve_note};
use super::synthesis::headings;
use super::synthesis::log_is_usable;
use crate::frontmatter::{self, SetFieldError};
use crate::memories::{Outcome, defer_unported, done, group_line};
use crate::platform::file_journal::sha256_hex;
use crate::platform::{files as platform_files, safe_io};
use crate::py;
use crate::usage;
use crate::yaml::Value;
use std::path::{Path, PathBuf};

pub(super) const CURATION_LOG: &str = ".curation-log";
pub(super) const ACTION: &str = "note-edit";

/// The refusal of a note command: `mem: <message>` on stderr, exit 2.
pub(super) fn refusal(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// A note as it was read: its file, its path below the root, its bytes, its text and its frontmatter mapping.
pub(super) struct Snapshot {
    pub path: PathBuf,
    pub rel: String,
    pub original: Vec<u8>,
    pub text: String,
    pub meta: Value,
}

/// `_note_locate`: the note `name` names; the listing of the candidates when it is ambiguous (exit 2) and
/// `no note` when it is none.
pub(super) fn locate(root: &Path, name: &str) -> Result<(PathBuf, String), Outcome> {
    match resolve_note(root, name, true) {
        Resolved::Many(rels) => Err(done(String::new(), ambiguous_text(name, &rels), 2)),
        Resolved::One(path, rel) if note_files(root).iter().any(|(_, _, other)| *other == rel) => {
            if safe_io::refuse_symlink_chain(root, &path).is_err() {
                return defer_unported("a link among the notes");
            }
            Ok((path, rel))
        }
        _ => Err(refusal(&format!("no note {name}"))),
    }
}

/// `common._set_field`: `text` with the frontmatter field `key` set (or removed for `None`); a field this port does
/// not write as Python does goes to Python.
pub(super) fn set_field(text: &str, key: &str, value: Option<&Value>) -> Result<String, Outcome> {
    frontmatter::set_field(text, key, value)
        .or_else(|_: SetFieldError| defer_unported("a field Python writes in its own way"))
}

/// `_section_span`: the lines of `text`, the index of the `## heading` line and of the line that ends its text; the
/// refusal when the note has no such section or more than one.
pub(super) fn section_span<'a>(
    text: &'a str,
    heading: &str,
) -> Result<(Vec<&'a str>, usize, usize), Outcome> {
    let lines: Vec<&str> = text.split('\n').collect();
    let first =
        frontmatter::split(text).map_or(0, |parts| text[..parts.end()].matches('\n').count());
    let heads = headings(&lines, first);
    let want = py::squash(heading.strip_prefix("## ").unwrap_or(heading));
    let hits: Vec<usize> = (0..heads.len())
        .filter(|&k| py::squash(heads[k].1) == want)
        .collect();
    let k = match hits.as_slice() {
        [] => return Err(refusal(&format!("no section '## {want}' in the note"))),
        [k] => *k,
        _ => {
            return Err(refusal(&format!(
                "the heading '## {want}' is repeated in the note: edit it by hand"
            )));
        }
    };
    let end = heads.get(k + 1).map_or(lines.len(), |(next, _)| *next);
    Ok((lines, heads[k].0, end))
}

/// `_note_snapshot`: the note read; `Defer` for what this port reads differently from Python.
pub(super) fn snapshot(root: &Path, path: &Path, rel: &str) -> Result<Snapshot, Outcome> {
    let Ok(original) = std::fs::read(path) else {
        return defer_unported("a note this port cannot read as Python does");
    };
    let Ok(text) = String::from_utf8(original.clone()) else {
        return defer_unported("a note that is not UTF-8");
    };
    if text.contains('\r') {
        return Err(refusal(&format!(
            "{rel} has CRLF line ends: convert it to LF first"
        )));
    }
    // Python reads past the mark; an editor on another OS may not, so a note that starts with one is not edited
    if text.starts_with('\u{feff}') {
        return Err(refusal(&format!(
            "{rel} starts with a byte-order mark: remove it first"
        )));
    }
    let kind = note_files(root)
        .into_iter()
        .find_map(|(kind, _, other)| (other == rel).then_some(kind));
    let Some(kind) = kind else {
        return defer_unported("a note this port does not list");
    };
    let note: Note = read_note(kind, path, rel.to_owned());
    if note.error.is_some() || !matches!(note.meta, Value::Map(_)) || note.text != text {
        return defer_unported("a note Python reads differently");
    }
    Ok(Snapshot {
        path: path.to_owned(),
        rel: rel.to_owned(),
        original,
        text,
        meta: note.meta,
    })
}

/// What the write needs, decided: the listings as they are now and the group id of the log entries.
pub(super) struct Prepared {
    pub listings: Held,
    pub group: String,
}

/// The state the write depends on, judged before the first write: the files can be written, the log is one Python
/// can append to, the index is one this port renders.
pub(super) fn prepare(
    root: &Path,
    snap: &Snapshot,
    new_group: &dyn Fn() -> Option<String>,
) -> Result<Prepared, Outcome> {
    let log = root.join(CURATION_LOG);
    if !log_is_usable(&log) {
        return defer_unported("a curation log Python cannot append to");
    }
    let writable = |path: &Path| platform_files::can_write(path);
    let folder_ok = snap.path.parent().is_some_and(writable);
    if !writable(&snap.path) || !folder_ok || (log.exists() && !writable(&log)) {
        return defer_unported("a file Python words the write error of");
    }
    let listings = listings_of(root)?;
    let Some(group) = new_group() else {
        return defer_unported("no random id for the log group");
    };
    Ok(Prepared { listings, group })
}

fn put_back_log(log: &Path, kept: Option<&[u8]>) {
    match kept {
        Some(bytes) => {
            let _ = safe_io::replace_file(log, bytes, None);
        }
        None => {
            let _ = std::fs::remove_file(log);
        }
    }
}

/// `_note_edit_rollback`: the note, the listings that changed and the log as they were.
fn roll_back(snap: &Snapshot, listings: &Held, log: &Path, kept: Option<&[u8]>, swapped: bool) {
    if swapped {
        let _ = safe_io::replace_file(&snap.path, &snap.original, None);
        for (path, bytes) in listings {
            if std::fs::read(path).ok().as_deref() != Some(bytes.as_slice()) {
                let _ = safe_io::replace_file(path, bytes, None);
            }
        }
    }
    put_back_log(log, kept);
}

/// The note and the index swapped, as Python's `try` block does.
fn swap(root: &Path, snap: &Snapshot, new: &str, swapped: &mut bool) -> Result<(), ()> {
    if std::fs::read(&snap.path).ok().as_deref() != Some(snap.original.as_slice()) {
        return Err(());
    }
    safe_io::replace_file(&snap.path, new.as_bytes(), None).map_err(|_| ())?;
    *swapped = true;
    render_pending(root)
        .map_err(|_| ())?
        .write()
        .map(|_| ())
        .map_err(|_| ())
}

/// `_commit_note_edit`: `new` written over the note through the undo log. A failure puts everything back and
/// hands the call to Python.
pub(super) fn commit(
    root: &Path,
    snap: &Snapshot,
    new: &str,
    prepared: &Prepared,
) -> Result<(), Outcome> {
    let log = root.join(CURATION_LOG);
    let kept = match std::fs::read(&log) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return defer_unported("a curation log Python cannot read"),
    };
    let entry = group_line(
        &usage::utc_now(),
        ACTION,
        (&snap.rel, &prepared.group),
        (&snap.text, &sha256_hex(new.as_bytes())),
    );
    let mut swapped = false;
    let written = safe_io::append_text(&log, &entry)
        .map_err(|_| ())
        .and_then(|()| swap(root, snap, new, &mut swapped));
    if written.is_err() {
        roll_back(snap, &prepared.listings, &log, kept.as_deref(), swapped);
        return defer_unported("a write Python words the error of");
    }
    let entries = log_entries(
        root,
        (&prepared.listings, &Held::new()),
        &prepared.group,
        ACTION,
        None,
    )?;
    if !entries.is_empty()
        && let Err(error) = safe_io::append_text(&log, &entries)
    {
        return Err(done(
            String::new(),
            format!("mem: {}\n", crate::files::io_error(&log, &error).message),
            2,
        ));
    }
    Ok(())
}
