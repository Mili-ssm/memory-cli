//! What `mem note confirm | dispute | edit` share (`commands/edit.py` `_note_locate`, `_note_snapshot`,
//! `_commit_note_edit`): the note the call names, as it was read, and the write of its new text through the undo
//! log.
//!
//! The decisions come first. The write follows Python's order (the undo entry, the note, the index, the entries of
//! the listings the index changed); a failure puts the note, the listings and the log back as they were.

use super::Note;
use super::Stop;
use super::answer::reason;
use super::discover::{note_files, read_note, unlisted_folder};
use super::index::render_pending;
use super::rename::{Held, keep_listings, listings_of, log_entries};
use super::resolve::{Resolved, ambiguous_text, resolve_note};
use super::synthesis::headings;
use super::synthesis::log_is_usable;
use crate::files;
use crate::frontmatter::{self, SetFieldError};
use crate::memories::{Outcome, done, group_line};
use crate::platform::file_journal::sha256_hex;
use crate::platform::store_write::Written;
use crate::platform::{files as platform_files, safe_io};
use crate::py;
use crate::usage;
use crate::yaml::Value;
use std::path::{Path, PathBuf};

pub(super) use crate::platform::store_write::CURATION_LOG;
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
    if let Some(problem) = unlisted_folder(root) {
        return Err(refusal(&problem));
    }
    match resolve_note(root, name, true) {
        Resolved::Many(rels) => Err(done(String::new(), ambiguous_text(name, &rels), 2)),
        Resolved::One(path, rel) if note_files(root).iter().any(|(_, _, other)| *other == rel) => {
            if safe_io::refuse_symlink_chain(root, &path).is_err() {
                return Err(refusal(&format!(
                    "{rel} is reached through a link: replace the link with the note"
                )));
            }
            Ok((path, rel))
        }
        _ => Err(refusal(&format!("no note {name}"))),
    }
}

/// `common._set_field`: `text` with the frontmatter field `key` set (or removed for `None`); the refusal when the
/// block cannot be rewritten.
pub(super) fn set_field(text: &str, key: &str, value: Option<&Value>) -> Result<String, Outcome> {
    frontmatter::set_field(text, key, value).map_err(|_: SetFieldError| {
        refusal(&format!(
            "the frontmatter field {key} cannot be rewritten: edit the note by hand"
        ))
    })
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

/// `_note_snapshot`: the note read; the refusal for one that cannot be read whole.
pub(super) fn snapshot(root: &Path, path: &Path, rel: &str) -> Result<Snapshot, Outcome> {
    let original = std::fs::read(path)
        .map_err(|error| refusal(&format!("{rel}: {}", files::io_error(path, &error).message)))?;
    let Ok(text) = String::from_utf8(original.clone()) else {
        return Err(refusal(&format!(
            "{rel} is not UTF-8 text: save it as UTF-8 first"
        )));
    };
    if text.contains('\r') {
        return Err(refusal(&format!(
            "{rel} has CRLF line ends: convert it to LF first"
        )));
    }
    let kind = note_files(root)
        .into_iter()
        .find_map(|(kind, _, other)| (other == rel).then_some(kind));
    let unread = |why: &str| refusal(&format!("{rel}: {why}: fix the note (mem check)"));
    let Some(kind) = kind else {
        return Err(unread("it is not listed as a note"));
    };
    let note: Note = read_note(kind, path, rel.to_owned());
    if let Some(error) = &note.error {
        return Err(unread(error));
    }
    if !matches!(note.meta, Value::Map(_))
        || note.text != text.strip_prefix('\u{feff}').unwrap_or(&text)
    {
        return Err(unread("its frontmatter cannot be read"));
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

/// The state the write depends on, judged before the first write: the files can be written, the log can be appended
/// to, the listings can be rebuilt.
pub(super) fn prepare(
    root: &Path,
    snap: &Snapshot,
    new_group: &dyn Fn() -> Option<String>,
) -> Result<Prepared, Outcome> {
    let log = root.join(CURATION_LOG);
    if !log_is_usable(&log) {
        return Err(refusal(&format!(
            "{CURATION_LOG} cannot be appended to: repair it first"
        )));
    }
    let writable = |path: &Path| platform_files::can_write(path);
    let folder_ok = snap.path.parent().is_some_and(writable);
    if !writable(&snap.path) || !folder_ok || (log.exists() && !writable(&log)) {
        return Err(refusal(&format!(
            "{}, its folder or {CURATION_LOG} cannot be written: check the permissions",
            snap.rel
        )));
    }
    let listings = listings_of(root)?;
    let Some(group) = new_group() else {
        return Err(refusal(
            "cannot make an id for the undo log: run the command again",
        ));
    };
    Ok(Prepared { listings, group })
}

/// The note and the index swapped, as Python's `try` block does, each file recorded in `written` as it changes.
fn swap(
    root: &Path,
    snap: &Snapshot,
    new: &str,
    listings: &Held,
    written: &mut Written,
) -> Result<(), String> {
    let failed = |error: &std::io::Error| files::io_error(&snap.path, error).message;
    if std::fs::read(&snap.path).map_err(|e| failed(&e))? != snap.original {
        return Err(format!(
            "{} changed since it was read: run the command again",
            snap.rel
        ));
    }
    safe_io::replace_file(&snap.path, new.as_bytes(), None).map_err(|e| failed(&e))?;
    written.file(&snap.path, Some(snap.original.clone()));
    match render_pending(root) {
        Ok(rendered) => {
            keep_listings(written, listings, &rendered);
            rendered.write().map(drop)
        }
        Err(Stop::Message(why)) => Err(format!("the index was not updated ({why})")),
        Err(Stop::Unsupported) => Err("the index was not updated".to_owned()),
    }
}

/// The log entry, the note, the index and the entries of the listings the index changed, in that order.
fn write_all(
    root: &Path,
    snap: &Snapshot,
    new: &str,
    prepared: &Prepared,
    written: &mut Written,
) -> Result<(), String> {
    let log = root.join(CURATION_LOG);
    let append = |written: &mut Written, text: &str| {
        written
            .append(&log, text)
            .map_err(|e| files::io_error(&log, &e).message)
    };
    let entry = group_line(
        &usage::utc_now(),
        ACTION,
        (&snap.rel, &prepared.group),
        (&snap.text, &sha256_hex(new.as_bytes())),
    );
    append(written, &entry)?;
    swap(root, snap, new, &prepared.listings, written)?;
    let entries = log_entries(
        root,
        (&prepared.listings, &Held::new()),
        &prepared.group,
        ACTION,
        None,
    )
    .map_err(|outcome| reason(&outcome))?;
    if entries.is_empty() {
        return Ok(());
    }
    append(written, &entries)
}

/// `_commit_note_edit`: `new` written over the note through the undo log. A failure puts everything back and is
/// the answer (exit 2).
pub(super) fn commit(
    root: &Path,
    snap: &Snapshot,
    new: &str,
    prepared: &Prepared,
) -> Result<(), Outcome> {
    let mut written = Written::default();
    write_all(root, snap, new, prepared, &mut written)
        .map_err(|why| refusal(&written.report(&why, "; nothing was written")))
}

#[cfg(test)]
mod tests;
