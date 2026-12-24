//! The note `mem synthesis add` writes with its section (`commands/synthesis.py` `_add_with_note`,
//! `_synthesis_note_new`, `_synthesis_note_checked`, `_synthesis_note_discard`): a knowledge note that links to the
//! section it summarizes, written through the same plan and writer as `mem new --part-of`.
//!
//! [`prepare`] makes every decision the note needs before anything is written (the section is not in the store
//! yet, so its link and stamp come from the text the caller is about to add). [`write`] then writes the note as
//! `mem new` does and requires that `check` finds no problem in it, as Python does; on any failure it removes the
//! note (and its domain folder when it made it) and puts the index back, and the caller puts the synthesis back.

use super::{Args, Decided, Decision, Link, failed, judge, write_note_saying};
use crate::files;
use crate::memories::Outcome;
use crate::notes::check::check;
use crate::notes::render_pending;
use crate::notes::synthesis::fingerprint;
use std::path::Path;

/// The options of the note, by what `_synthesis_note_new` passes to `new_note`.
pub(in crate::notes) struct NoteFields<'a> {
    pub slug: &'a str,
    pub claim: &'a str,
    pub confidence: &'a str,
    pub level: &'a str,
    pub origin: &'a str,
}

/// Why the note cannot be written: Python's refusal worded, or the outcome that ends the call (a deferral).
pub(in crate::notes) enum Held {
    Refused(String),
    Outcome(Outcome),
}

/// The note, decided: what `write` needs.
pub(in crate::notes) struct Prepared {
    decided: Decided,
    /// Whether the note's folder does not exist yet: a failed add removes it.
    folder_is_new: bool,
}

/// The note and the section it links to.
pub(in crate::notes) struct Section<'a> {
    /// `<synthesis>#<section handle>`.
    pub part_of: String,
    /// The section's text as it will be stored.
    pub text: &'a str,
}

/// `_synthesis_note_new`'s decisions: the note's plan, its paths and the checks that need the store.
pub(in crate::notes) fn prepare(
    (root, today): (&Path, &str),
    topics: &[String],
    (fields, body): (&NoteFields, &str),
    section: &Section,
) -> Result<Prepared, Held> {
    // `new_note` takes the topics as a list; the plan reads a comma list, so a topic it would cut differently
    // (or read as several) is left to Python.
    if topics
        .iter()
        .any(|topic| topic.contains(',') || topic.trim() != topic || topic.is_empty())
    {
        return Err(Held::Outcome(unported(
            "a topic the note's plan reads differently",
        )));
    }
    let Some(stamp) = fingerprint(section.text) else {
        return Err(Held::Outcome(unported("a part this port does not judge")));
    };
    let joined = topics.join(",");
    let given = [
        ("slug", fields.slug),
        ("topics", joined.as_str()),
        ("claim", fields.claim),
        ("confidence", fields.confidence),
        ("level", fields.level),
        ("origin", fields.origin),
        ("part_of", section.part_of.as_str()),
        ("part_of_hash", stamp.as_str()),
    ];
    let link = Link {
        part_of: section.part_of.clone(),
        stamp: stamp.clone(),
        text: section.text.to_owned(),
    };
    let decision = judge(
        ("knowledge", today),
        root,
        &Args(&given),
        (Some(body), Some(&link)),
    )
    .map_err(Held::Outcome)?;
    let decided = match decision {
        Decision::Write(decided) => decided,
        Decision::Refused(message) => return Err(Held::Refused(message)),
    };
    let folder = root.join(&decided.plan.rel);
    let folder_is_new = folder.parent().is_none_or(|folder| !folder.exists());
    Ok(Prepared {
        decided,
        folder_is_new,
    })
}

fn unported(why: &'static str) -> Outcome {
    Outcome::unported(why)
}

/// Writes the note and requires `check` to find nothing in it; returns its path below the store. On a failure the
/// note is removed again (`_synthesis_note_discard`) and the answer is the failure; a note or folder that cannot be
/// removed is a native failure that names it (never a hand-over, which would write the section a second time).
pub(in crate::notes) fn write(root: &Path, prepared: &Prepared) -> Result<String, Outcome> {
    let rel = prepared.decided.plan.rel.as_str();
    let outcome = write_note_saying(root, &prepared.decided, |_, why| {
        format!("nothing was written: the index was not updated ({why}): fix it, then retry")
    })
    .and_then(|()| found_clean(root, rel));
    let Err(original) = outcome else {
        return Ok(rel.to_owned());
    };
    match discard(root, prepared) {
        Ok(()) => Err(original),
        Err(left) => Err(failed(&format!(
            "{}; the note could not be removed again: {left}",
            reason(&original)
        ))),
    }
}

/// What an outcome that ended the call says, for a message that adds to it.
pub(in crate::notes) fn reason(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Defer(deferral) => deferral.why.to_string(),
        Outcome::Done { stderr, .. } => stderr.trim_end().trim_start_matches("mem: ").to_owned(),
    }
}

/// `_synthesis_note_checked`: no problem of `check` in the note.
fn found_clean(root: &Path, rel: &str) -> Result<(), Outcome> {
    let Ok(problems) = check(root) else {
        return Err(unported("a store whose check Python words itself"));
    };
    let found: Vec<String> = problems
        .iter()
        .filter(|problem| problem.path == rel)
        .map(ToString::to_string)
        .collect();
    if found.is_empty() {
        return Ok(());
    }
    Err(failed(&format!(
        "the note has {} problems, so nothing was written: {}",
        found.len(),
        found.join("; ")
    )))
}

/// `_synthesis_note_discard`: the note, its folder when the add made it and nothing else is in it (a file another
/// process put there survives), and the listings made right again. `Err` names what could not be removed or written.
fn discard(root: &Path, prepared: &Prepared) -> Result<(), String> {
    let target = root.join(&prepared.decided.plan.rel);
    let mut left = Vec::new();
    let mut remove = |result: std::io::Result<()>, path: &Path| match result {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            left.push(files::io_error(path, &error).message);
        }
        _ => {}
    };
    remove(std::fs::remove_file(&target), &target);
    if prepared.folder_is_new {
        let folder = target.parent().unwrap_or(root);
        // a folder that still holds another process's file stays with it
        let emptied = std::fs::remove_dir(folder).or_else(|error| {
            if error.kind() == std::io::ErrorKind::DirectoryNotEmpty {
                Ok(())
            } else {
                Err(error)
            }
        });
        remove(emptied, folder);
    }
    if let Ok(rendered) = render_pending(root)
        && let Err(message) = rendered.write()
    {
        left.push(message);
    }
    if left.is_empty() {
        Ok(())
    } else {
        Err(left.join("; "))
    }
}

#[cfg(test)]
mod tests;
