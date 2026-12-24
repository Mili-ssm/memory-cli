//! `mem synthesis rename s:HANDLE#SECTION NEW_HEADING [--owner-approved]` and `mem synthesis remove
//! s:HANDLE#SECTION` (`commands/synthesis.py` `_structure`, `_structure_section_plan`, `_part_of_notes`,
//! `_log_group_ahead`; `syntheses/edit.py` `renamed_section`, `without_section`): a section's heading is renamed or
//! the section taken out, and the knowledge notes that are part of it follow (`part_of` renamed or removed).
//!
//! The decisions come first, in Python's order: the heading scans (rename), the synthesis, the section, the new text
//! of the file, the new text of each note, whether every file can be written. Every refusal of Python's is answered
//! with exit code 2 and its words. A synthesis Python loads with an error this port cannot tell for certain, a
//! heading with an accent, a note that is part of the section and has a carriage return or a byte order mark, a
//! `part_of` value the emitter does not write as Python does, and a curation log Python cannot append to go to
//! Python before any write. The writes are `logged::write_logged`'s: the group entries in the store's curation log,
//! then each file (everything is put back when one cannot be written), then the usage line. Python takes no write
//! lock and touches no index for these commands.
//!
//! `detach` (`detach.rs`) ends in the same [`ready`] and [`finish`].

use super::covered::broken_reason;
use super::logged::{Change, require_writable, write_logged};
use super::part::unusable_log;
use super::part::{log_is_usable, split_ref};
use super::plan::is_handle;
use super::section::{self, Refused};
use crate::config::Env;
use crate::files;
use crate::frontmatter::set_field;
use crate::memories::{Outcome, Screened, done, group_line, screen_refusing, writable_store};
use crate::notes::discover::{normalized, note_files, split, split_stored};
use crate::notes::meta;
use crate::notes::resolve::handle as note_handle;
use crate::platform::{file_journal::sha256_hex, safe_io};
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};

pub(super) const FOLDER: &str = "syntheses";
pub(super) use crate::platform::store_write::CURATION_LOG;

/// The two commands, with what `rename` also takes.
#[derive(Debug, Clone, Copy)]
pub enum Action<'a> {
    Rename { heading: &'a str, approved: bool },
    Remove,
}

impl Action<'_> {
    fn name(self) -> &'static str {
        match self {
            Action::Rename { .. } => "rename",
            Action::Remove => "remove",
        }
    }
}

/// What the call asks.
pub struct SectionRequest<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub action: Action<'a>,
    /// `s:HANDLE#SECTION`, as given.
    pub target: &'a str,
    pub today: &'a str,
    /// The id of the group the log entries share (`uuid.uuid4().hex`); `None` when it cannot be made.
    pub new_group: &'a dyn Fn() -> Option<String>,
}

pub(super) fn refused(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// A note that is part of the section, as it was read.
pub(super) struct Member {
    pub path: PathBuf,
    pub rel: String,
    pub text: String,
    /// Its `part_of_hash` field, when it has one.
    pub stamp: Option<Value>,
}

/// `Path` order: component by component, by code point.
fn path_order(a: &str, b: &str) -> Ordering {
    let parts = |rel: &str| -> Vec<Vec<u32>> {
        rel.split('/')
            .map(|part| files::code_points(part).collect())
            .collect()
    };
    parts(a).cmp(&parts(b))
}

/// `_part_of_notes`: the notes whose `part_of` is `reference`, sorted by path. `Err` for a member this port does not
/// read as Python does.
pub(super) fn members_of(root: &Path, reference: &str) -> Result<Vec<Member>, Outcome> {
    Ok(members_of_each(root, &[reference])?.remove(0))
}

/// `members_of` for several references in one read of the store: the members of each, in the order asked.
pub(super) fn members_of_each(
    root: &Path,
    references: &[&str],
) -> Result<Vec<Vec<Member>>, Outcome> {
    let mut found: Vec<Vec<Member>> = references.iter().map(|_| Vec::new()).collect();
    for (_, path, rel) in note_files(root) {
        let Some(text) = std::fs::read(&path)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
        else {
            continue; // Python skips a file it cannot read or decode
        };
        // A lone CR inside the frontmatter: libyaml reads it as a line break, as the LF text does; only a member of
        // these syntheses is left to Python, any other note is skipped as before.
        let stored = split_stored(&text);
        let lone_cr = stored.is_none();
        let Ok((data, _, _)) = stored.unwrap_or_else(|| split(&normalized(&text))) else {
            continue;
        };
        let Some(Value::Str(part)) = meta::get(&data, "part_of") else {
            continue;
        };
        let Some(slot) = references.iter().position(|reference| reference == part) else {
            continue;
        };
        if lone_cr {
            return Err(refused(&format!(
                "{rel} has CRLF line ends: convert it to LF first"
            )));
        }
        let stamp = meta::get(&data, "part_of_hash").cloned();
        found[slot].push(Member {
            path,
            rel,
            text,
            stamp,
        });
    }
    for members in &mut found {
        members.sort_by(|a, b| path_order(&a.rel, &b.rel));
    }
    Ok(found)
}

/// What the plan of one command is made of: the files, the lines it prints, the curation log and its group entries.
pub(super) struct Planned {
    pub changes: Vec<Change>,
    /// The root-relative path of each change.
    pub rels: Vec<String>,
    pub lines: Vec<String>,
}

/// `_log_group_ahead`: one entry per file, sharing the group, holding its text before and the digest of its text after.
pub(super) fn group_entries(planned: &Planned, action: &str, group: &str, now: &str) -> String {
    planned
        .changes
        .iter()
        .zip(&planned.rels)
        .map(|(change, rel)| {
            let before = String::from_utf8_lossy(&change.old);
            group_line(
                now,
                action,
                (rel, group),
                (&before, &sha256_hex(&change.new)),
            )
        })
        .collect()
}

/// The last decisions, before any write: the files writable (Python's refusal), the log one Python can append to.
pub(super) fn ready(planned: &Planned, root: &Path) -> Result<(), Stop> {
    require_writable(&planned.changes).map_err(Stop::Refused)?;
    if log_is_usable(&root.join(CURATION_LOG)) {
        Ok(())
    } else {
        Err(Stop::Refused(unusable_log(&root.join(CURATION_LOG))))
    }
}

/// The writes (`logged::write_logged`; `write_log` appends the undo to the store's log), then the usage line and the
/// answer.
pub(super) fn finish(
    (env, root, cwd): (&Env, &Path, Option<&Path>),
    action: &str,
    planned: &Planned,
    write_log: &dyn Fn() -> io::Result<()>,
) -> Outcome {
    if let Err(message) = write_logged(&planned.changes, &root.join(CURATION_LOG), write_log) {
        return refused(&message);
    }
    usage::log_usage(
        Some(root),
        &[
            ("cmd", Json::Str("synthesis".to_owned())),
            ("action", Json::Str(action.to_owned())),
        ],
        env,
        &usage::utc_stamp(env),
        cwd,
    );
    done(format!("{}\n", planned.lines.join("\n")), String::new(), 0)
}

/// The text of the synthesis, or Python's refusal for one that does not load (`load_one`).
pub(super) fn synthesis_text(path: &Path, handle: &str) -> Result<String, Stop> {
    let Some(text) = std::fs::read(path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Err(Stop::Refused(format!(
            "{handle}.md cannot be read as UTF-8 text"
        )));
    };
    match broken_reason(&text) {
        Ok(None) => Ok(text),
        Ok(Some(reason)) => Err(Stop::Refused(format!("{handle}.md: {reason}"))),
        Err(_) => Err(Stop::Refused(format!(
            "{handle}.md: its frontmatter is not valid YAML"
        ))),
    }
}

/// `edit._lf`: Python refuses to edit a note that holds a carriage return.
pub(super) fn lf(text: &str, rel: &str) -> Result<(), Stop> {
    if text.contains('\r') {
        return Err(Stop::Refused(format!(
            "{rel} has CRLF line ends: convert it to LF first"
        )));
    }
    Ok(())
}

/// What to say of a note whose frontmatter cannot be edited.
pub(super) fn unwritable(rel: &str) -> String {
    format!("{rel}: its frontmatter cannot be edited; fix it, then retry")
}

/// The new text of each member: `part_of` set to `new` (a rename) or `part_of` and `part_of_hash` removed.
fn members_after(members: &[Member], new_part_of: Option<&str>) -> Result<Vec<String>, Stop> {
    members
        .iter()
        .map(|member| {
            lf(&member.text, &member.rel)?;
            let unwritten = |_| Stop::Refused(unwritable(&member.rel));
            match new_part_of {
                Some(part_of) => set_field(
                    &member.text,
                    "part_of",
                    Some(&Value::Str(part_of.to_owned())),
                )
                .map_err(unwritten),
                None => set_field(&member.text, "part_of", None)
                    .and_then(|text| set_field(&text, "part_of_hash", None))
                    .map_err(unwritten),
            }
        })
        .collect()
}

/// Runs `mem synthesis rename` or `remove`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn restructure_section(call: &SectionRequest) -> Outcome {
    let root = match writable_store(call.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let screened = match call.action {
        Action::Rename { heading, approved } => {
            match screen_refusing(
                call.env,
                (&[heading], &[heading]),
                "synthesis",
                true,
                approved,
            ) {
                Ok(screened) => Some(screened),
                Err(outcome) => return outcome,
            }
        }
        Action::Remove => None,
    };
    // Python made the forbidden-terms list while it scanned, so a refusal after the scans makes it too
    let fail = |message: &str| match screened.as_ref().map(Screened::make_list) {
        Some(Err(outcome)) => outcome,
        _ => refused(message),
    };
    let (planned, group) = match plan(call, root) {
        Ok(found) => found,
        Err(Stop::Refused(message)) => return fail(&message),
        Err(Stop::Outcome(outcome)) => return outcome,
    };
    match ready(&planned, root) {
        Ok(()) => {}
        Err(Stop::Refused(message)) => return fail(&message),
        Err(Stop::Outcome(outcome)) => return outcome,
    }
    if let Some(Err(outcome)) = screened.as_ref().map(Screened::make_list) {
        return outcome;
    }
    let action = call.action.name();
    let entries = group_entries(&planned, action, &group, &usage::utc_now());
    let log = root.join(CURATION_LOG);
    finish((call.env, root, call.cwd), action, &planned, &|| {
        safe_io::append_text(&log, &entries)
    })
}

/// Why a plan stops.
pub(super) enum Stop {
    Refused(String),
    Outcome(Outcome),
}

impl From<Outcome> for Stop {
    fn from(outcome: Outcome) -> Self {
        Stop::Outcome(outcome)
    }
}

impl From<Refused> for Stop {
    fn from(refusal: Refused) -> Self {
        match refusal {
            Refused::Message(message) => Stop::Refused(message),
            Refused::Unjudged(why) | Refused::Crash(why) => Stop::Refused(why.to_owned()),
        }
    }
}

/// `_structure_plan` for a section: the files with their old and new bytes, the lines and the group of the log.
fn plan(call: &SectionRequest, root: &Path) -> Result<(Planned, String), Stop> {
    let (handle, section) = split_ref(call.target);
    let path = root.join(FOLDER).join(format!("{handle}.md"));
    if !is_handle(handle) || !files::is_file(&path) {
        return Err(Stop::Refused(format!("no synthesis named {}", call.target)));
    }
    let Some(section) = section else {
        let action = call.action.name();
        return Err(Stop::Refused(format!(
            "{action} takes s:<handle>#<section handle>"
        )));
    };
    let reference = format!("{handle}#{section}");
    let members = members_of(root, &reference)?;
    let old = synthesis_text(&path, handle)?;
    let name = (handle, section);
    let (new, new_part_of, lines) = match call.action {
        Action::Rename { heading, .. } => {
            let edited = section::renamed(&old, name, heading, call.today)?;
            let part_of = format!("{handle}#{}", edited.handle);
            let first = format!("s:{part_of}\trenamed from {section}");
            let followers = members
                .iter()
                .map(|m| format!("{}\tpart of s:{part_of}", note_handle(&m.rel)));
            let lines: Vec<String> = std::iter::once(first).chain(followers).collect();
            (edited.text, Some(part_of), lines)
        }
        Action::Remove => {
            let text = section::without(&old, name, call.today)?;
            let first = format!("s:{reference}\tremoved");
            let followers = members
                .iter()
                .map(|m| format!("{}\tdetached from s:{reference}", note_handle(&m.rel)));
            (
                text,
                None,
                std::iter::once(first).chain(followers).collect(),
            )
        }
    };
    let after = members_after(&members, new_part_of.as_deref())?;
    let mut changes = vec![Change {
        path,
        old: old.into_bytes(),
        new: new.into_bytes(),
    }];
    let mut rels = vec![format!("{FOLDER}/{handle}.md")];
    for (member, text) in members.into_iter().zip(after) {
        changes.push(Change {
            path: member.path,
            old: member.text.into_bytes(),
            new: text.into_bytes(),
        });
        rels.push(member.rel);
    }
    let group =
        (call.new_group)().ok_or_else(|| Stop::Refused("no source of randomness".to_owned()))?;
    Ok((
        Planned {
            changes,
            rels,
            lines,
        },
        group,
    ))
}

#[cfg(test)]
mod tests;
