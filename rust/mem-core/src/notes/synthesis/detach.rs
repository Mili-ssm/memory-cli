//! `mem synthesis detach NOTE` (`commands/synthesis.py` `_structure_detach_plan`, `commands/synthesis.py` `_detached`,
//! `commands/edit.py` `_log_note`): a note loses its `part_of` and `part_of_hash`.
//!
//! The decisions come first, in Python's order: the note (a path, a handle or a prefix; one of the typed notes), its
//! `part_of`, whether the file can be written; every refusal of Python's is answered with exit code 2 and its
//! words (a note with a carriage return is one: `edit._lf`). A note whose frontmatter this port does not read as
//! Python does (a lone carriage return inside it), and a curation log Python cannot append to go to Python before any write. The writes are those of
//! `structure::finish`: the log line holding the note as it was, then the note, then the usage line.

use super::link::ambiguous;
use super::logged::Change;
use super::structure::{CURATION_LOG, Planned, Stop, finish, lf, ready, refused};
use crate::config::Env;
use crate::files;
use crate::frontmatter::set_field;
use crate::memories::{Outcome, log_text_before, writable_store};
use crate::notes::discover::{note_files, split_stored};
use crate::notes::meta;
use crate::notes::resolve::{Resolved, handle, resolve_note};
use crate::usage;
use crate::yaml::Value;
use std::path::Path;

/// What the call asks.
pub struct DetachRequest<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub note: &'a str,
}

/// Runs `mem synthesis detach`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn detach_note(call: &DetachRequest) -> Outcome {
    let root = match writable_store(call.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let (path, rel) = match resolve_note(root, call.note, true) {
        Resolved::Many(found) => return ambiguous(call.note, &found),
        Resolved::None => return refused(&format!("no note {}", call.note)),
        Resolved::One(path, rel) => (path, rel),
    };
    let typed = files::real_path(root)
        .is_ok_and(|real| note_files(&real).iter().any(|(_, _, found)| *found == rel));
    if !typed {
        return refused(&format!("no note {}", call.note));
    }
    let Some(text) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Outcome::unported("a note Python reads or words differently");
    };
    let Some(Ok((data, _, _))) = split_stored(&text) else {
        return Outcome::unported("a note Python reads or words differently");
    };
    let Some(Value::Str(part)) = meta::get(&data, "part_of") else {
        return refused(&format!("{} is not part of a synthesis", handle(&rel)));
    };
    if let Err(Stop::Refused(message)) = lf(&text, &rel) {
        return refused(&message);
    }
    let Ok(after) =
        set_field(&text, "part_of", None).and_then(|t| set_field(&t, "part_of_hash", None))
    else {
        return Outcome::unported("a note Python words differently");
    };
    let planned = Planned {
        lines: vec![format!("{}\tdetached from s:{part}", handle(&rel))],
        changes: vec![Change {
            path,
            old: text.clone().into_bytes(),
            new: after.into_bytes(),
        }],
        rels: vec![rel.clone()],
    };
    let log = root.join(CURATION_LOG);
    // `edit._log_note` stamps with the real clock, which no test pin changes
    let write_log = || log_text_before(&log, (&rel, "detach"), &text, &usage::utc_now());
    match ready(&planned, root) {
        Ok(()) => finish((call.env, root, call.cwd), "detach", &planned, &write_log),
        Err(Stop::Refused(message)) => refused(&message),
        Err(Stop::Outcome(outcome)) => outcome,
    }
}

#[cfg(test)]
mod tests;
