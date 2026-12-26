//! `mem synthesis attach NOTE s:HANDLE#SECTION` (`commands/edit.py` `_attach`) and the section a note is linked to
//! (`commands/common.py` `_section_ref`, shared with `mem new --part-of`).
//!
//! Native for a knowledge note this port reads as Python does (UTF-8) and a synthesis it
//! loads or knows for certain that Python does not (`covered::broken_reason`). The decisions (the note, the
//! section, the new text, the log) come first and any of them can hand the call to Python; every refusal of
//! Python's is answered with exit code 2 and its words (no note, ambiguous, not a knowledge note, a synthesis that
//! does not load, no such section) and, for a note with no frontmatter, after the log line Python writes first.
//! A synthesis with carriage returns is read as Python reads it (its section's text keeps them). A note with carriage returns or a byte order mark is linked as `_read_text` gives it (LF, no mark) with the log line holding its bytes. Left to Python: a synthesis whose error is not one this
//! port can tell, a log Python cannot append to (its message carries the system's error text), and the argparse
//! answers (clap's own text comes later, owner ruling). The writes follow in Python's order: the log
//! line holding the note as it was, then the note, then the usage line. Python takes no write lock and touches no
//! index for this command.

use super::covered::broken_reason;
use super::part::{linked_log_refusal, log_is_usable, split_ref};
use super::{load_one, note_fingerprint, plan::is_handle, set_part_of};
use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, done, log_text_before, writable_store};
use crate::notes::discover::normalized;
use crate::notes::resolve::{Resolved, ambiguous_text, handle, resolve_note};
use crate::platform::safe_io;
use crate::platform::store_write::CURATION_LOG;
use crate::usage::{self, Json};
use std::path::Path;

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

/// `_section_ref` for a synthesis that does not load: Python's message when the error is one this port sees for
/// certain (`covered::broken_reason`), else a deferral.
fn failed_to_load(root: &Path, name: &str) -> Unlinked {
    let file = format!("{name}.md");
    let reason = std::fs::read(root.join("syntheses").join(&file))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| broken_reason(&text).ok().flatten());
    match reason {
        Some(reason) => Unlinked::Refused(format!("{file}: {reason}")),
        None => Unlinked::Defer("a synthesis Python reads differently"),
    }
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
        return Err(failed_to_load(root, name));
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
pub(super) fn ambiguous(arg: &str, found: &[String]) -> Outcome {
    done(String::new(), ambiguous_text(arg, found), 2)
}

/// The note as Python reads it (`_read_text`: LF endings, no BOM) and what the call makes of it.
enum Read {
    /// The new text of the note.
    Linked { before: String, after: String },
    /// Python logs the note and then refuses: it has no frontmatter.
    NoFrontmatter { before: String },
    /// Something this port does not judge.
    Unjudged,
}

fn read_note(path: &Path, rel: &str, linked: &Linked) -> Read {
    let Some(text) = std::fs::read(path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Read::Unjudged;
    };
    let Some(stamp) = note_fingerprint(&linked.text, &format!("../{rel}")) else {
        return Read::Unjudged;
    };
    // `_read_text`: the link is put into the text with its BOM and carriage returns gone; the log holds the bytes
    match set_part_of(&normalized(&text), &linked.part_of, &stamp) {
        Some(after) => Read::Linked {
            before: text,
            after,
        },
        None => Read::NoFrontmatter { before: text },
    }
}

/// Runs `mem synthesis attach`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn attach_note(call: &AttachRequest) -> Outcome {
    let root = match writable_store(call.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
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
        Err(Unlinked::Defer(why)) => return Outcome::unported(why),
    };
    let read = read_note(&path, &rel, &linked);
    if matches!(read, Read::Unjudged) {
        return Outcome::unported("a note Python reads or words differently");
    }
    let log = root.join(CURATION_LOG);
    if let Some(refusal) = linked_log_refusal(&log, 2) {
        return refusal;
    }
    if !log_is_usable(&log) {
        return Outcome::unported("a curation log Python cannot append to");
    }
    let (Read::Linked { before, .. } | Read::NoFrontmatter { before }) = &read else {
        return Outcome::unported("a note Python reads or words differently");
    };
    // `edit._log_note` stamps with the real clock, which no test pin changes (the usage line below does honor it).
    if let Err(error) = log_text_before(&log, (&rel, "attach"), before, &usage::utc_now()) {
        return refused(&files::io_error(&log, &error).message);
    }
    let Read::Linked { after, .. } = &read else {
        // Python wrote the log line, then found no frontmatter to put the link in
        return refused("the note has no frontmatter");
    };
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
