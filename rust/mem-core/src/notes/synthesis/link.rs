//! `mem synthesis attach NOTE s:HANDLE#SECTION` (`commands/edit.py` `_attach`) and the section a note is linked to
//! (`commands/common.py` `_section_ref`, shared with `mem new --part-of`).
//!
//! Native for a knowledge note this port reads as Python does (UTF-8, LF, no byte order mark, a frontmatter block)
//! and a synthesis it loads. The decisions (the note, the section, the new text, the log) come first and any of
//! them can hand the call to Python; the refusals Python words before it writes (no note, ambiguous, not a
//! knowledge note, no such section) are answered with exit code 2. The writes follow in Python's order: the log
//! line holding the note as it was, then the note, then the usage line. Python takes no write lock and touches no
//! index for this command.

use super::part::{log_is_usable, split_ref};
use super::{STORE_MARKER, load_one, note_fingerprint, plan::is_handle, set_part_of};
use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, done, log_text_before};
use crate::notes::resolve::{Resolved, handle, resolve_note};
use crate::platform::safe_io;
use crate::usage::{self, Json};
use std::path::Path;

const BOM: &str = "\u{feff}";
const LISTED: usize = 10;

/// A section a note links to: `part_of` and the text its stamp comes from.
pub(in crate::notes) struct Linked {
    /// `<synthesis handle>#<section handle>`.
    pub part_of: String,
    pub text: String,
}

/// Why a section reference gives no [`Linked`].
pub(in crate::notes) enum Unlinked {
    /// Python's `ValueError` text.
    Refused(String),
    /// Something this port does not judge as Python does.
    Defer(&'static str),
}

/// `_section_ref`: the section `s:<handle>#<section>` names.
pub(in crate::notes) fn section_ref(root: &Path, reference: &str) -> Result<Linked, Unlinked> {
    let (name, section) = split_ref(reference);
    let missing = || {
        Unlinked::Refused(format!(
            "{reference} must name an existing synthesis section: s:<handle>#<section handle>"
        ))
    };
    if !is_handle(name) {
        return Err(missing());
    }
    let Some(section) = section else {
        return Err(missing());
    };
    let Ok(found) = load_one(root, name) else {
        return Err(Unlinked::Defer("a synthesis Python reads differently"));
    };
    let Some((loaded, _)) = found else {
        return Err(missing());
    };
    let Some(part) = loaded.sections.iter().find(|s| s.handle == section) else {
        return Err(Unlinked::Refused(format!(
            "no section {section} in s:{name}"
        )));
    };
    if !is_handle(&part.handle) {
        return Err(Unlinked::Defer("a section handle this port does not word"));
    }
    Ok(Linked {
        part_of: format!("{name}#{}", part.handle),
        text: part.text.clone(),
    })
}

/// What the call asks.
pub struct AttachRequest<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub note: &'a str,
    pub target: &'a str,
}

fn refused(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// `_ambiguous`: the first ten matches.
fn ambiguous(arg: &str, found: &[String]) -> Outcome {
    let mut text = format!("ambiguous: {arg} matches {} notes:\n", found.len());
    for rel in found.iter().take(LISTED) {
        text.push_str(rel);
        text.push('\n');
    }
    done(String::new(), text, 2)
}

/// The note as Python reads it (`_read_text` changes nothing in it) and its new text; `None` for what this port does
/// not judge.
fn linked_text(path: &Path, rel: &str, linked: &Linked) -> Option<(String, String)> {
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    if text.contains('\r') || text.starts_with(BOM) {
        return None;
    }
    let stamp = note_fingerprint(&linked.text, &format!("../{rel}"))?;
    let new = set_part_of(&text, &linked.part_of, &stamp)?;
    Some((text, new))
}

/// Runs `mem synthesis attach`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn attach_note(call: &AttachRequest) -> Outcome {
    let Some(root) = call
        .store
        .filter(|s| s.is_dir() && s.join(STORE_MARKER).is_file())
    else {
        return Outcome::Defer("no writable store".to_owned());
    };
    let (path, rel) = match resolve_note(root, call.note, true) {
        Resolved::Many(found) => return ambiguous(call.note, &found),
        Resolved::None => return refused(&format!("no note {}", call.note)),
        Resolved::One(path, rel) => (path, rel),
    };
    if !rel.starts_with("knowledge/") {
        return refused(&format!(
            "{rel} is not a knowledge note: only knowledge notes are part of a synthesis"
        ));
    }
    let linked = match section_ref(root, call.target) {
        Ok(linked) => linked,
        Err(Unlinked::Refused(message)) => return refused(&message),
        Err(Unlinked::Defer(why)) => return Outcome::Defer(why.to_owned()),
    };
    let Some((before, after)) = linked_text(&path, &rel, &linked) else {
        return Outcome::Defer("a note Python reads or words differently".to_owned());
    };
    let log = root.join(".curation-log");
    if !log_is_usable(&log) {
        return Outcome::Defer("a curation log Python cannot append to".to_owned());
    }
    // `edit._log_note` stamps with the real clock, which no test pin changes (the usage line below does honor it).
    if let Err(error) = log_text_before(&log, (&rel, "attach"), &before, &usage::utc_now()) {
        return refused(&files::io_error(&log, &error).message);
    }
    if let Err(error) = safe_io::replace_file(&path, after.as_bytes(), None) {
        return refused(&files::io_error(&path, &error).message);
    }
    usage::log_usage(
        Some(root),
        &[
            ("cmd", Json::Str("synthesis".to_owned())),
            ("action", Json::Str("attach".to_owned())),
        ],
        call.env,
        &usage::utc_stamp(call.env),
        call.cwd,
    );
    done(
        format!("{}\tpart of s:{}\n", handle(&rel), linked.part_of),
        String::new(),
        0,
    )
}

#[cfg(test)]
mod tests;
