//! What `mem synthesis integrate` will do for a file of `append` and `unit N` rows (`commands/integrate.py` `integrate_changes`):
//! per row the reason it is refused or the change it makes, then every file with its old and new bytes, as Python
//! builds them. Nothing is written here.
//!
//! The reads happen as the rows ask for them (the note, the part, the forbidden terms); every answer this port
//! cannot word or compute as Python does is [`Unjudged`], and the command hands the call to Python.

use super::rows::{Action, Row};
use super::{flat, handle_of, is_knowledge_rel};
use crate::config::{self, Env};
use crate::files;
use crate::frontmatter::set_field;
use crate::memories::scan::{Term, read_terms, secret_in, term_hits};
use crate::notes::discover::{note_files, read_text, split};
use crate::notes::discover_notes;
use crate::notes::meta::get;
use crate::notes::resolve::{Resolved, resolve_note};
use crate::notes::synthesis::{
    Added, append_claim, apply_part_text, bumped, fingerprint, is_current, is_handle, is_listed,
    is_summary, load_one, note_fingerprint, set_part_of, unit_texts, with_reference,
};
use crate::py;
use crate::yaml::Value;
use std::collections::HashSet;
use std::path::Path;

/// A case this port does not judge as Python does.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::notes) struct Unjudged;

/// One file the integration writes, with its bytes as they were read and as they will be.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::notes) struct FileChange {
    /// The path from the store, with `/`.
    pub rel: String,
    pub old: Vec<u8>,
    pub new: Vec<u8>,
}

/// The files, the output lines and how many rows were applied.
#[derive(Debug)]
pub(super) struct Plan {
    pub changes: Vec<FileChange>,
    pub lines: Vec<String>,
    pub applied: usize,
}

const STATE_REFUSALS: [(&str, &str); 3] = [
    ("part_of", "already part of a synthesis"),
    ("superseded_by", "superseded"),
    ("disputed", "disputed"),
];
const FORBIDDEN_TERMS: &str = "forbidden-terms";
const BOM: [u8; 3] = [0xef, 0xbb, 0xbf];

/// A part as it was read, and as the rows applied so far leave it (`_Part`).
struct Part {
    rel: String,
    original: Vec<u8>,
    handle: String,
    section: String,
    old: String,
    text: String,
}

/// A note that joins a part (`_Joined`).
struct Joined {
    rel: String,
    original: Vec<u8>,
    part: usize,
}

/// What reading the part a row names gave: its index in the parts read, or why it cannot take a note.
enum Read {
    Part(usize),
    Refused(String),
}

#[derive(Default)]
struct Counts {
    appended: usize,
    referenced: usize,
    refused: usize,
}

struct Build<'a> {
    root: &'a Path,
    env: &'a Env,
    terms: Option<Vec<Term>>,
    parts: Vec<Part>,
    reads: Vec<(String, Read)>,
    joined: Vec<Joined>,
    named: HashSet<String>,
    counts: Vec<(String, Counts)>,
    lines: Vec<String>,
}

/// `_state_refusal`.
fn state_refusal(meta: &Value) -> Option<&'static str> {
    STATE_REFUSALS
        .iter()
        .find(|(key, _)| get(meta, key).is_some_and(|value| *value != Value::Null))
        .map(|(_, reason)| *reason)
}

/// `_claim_of`: the note's claim on one line; empty when it is missing or not text.
fn claim_of(meta: &Value) -> String {
    match get(meta, "claim") {
        Some(Value::Str(text)) => flat(text),
        _ => String::new(),
    }
}

impl<'a> Build<'a> {
    fn new(root: &'a Path, env: &'a Env) -> Self {
        Build {
            root,
            env,
            terms: None,
            parts: Vec::new(),
            reads: Vec::new(),
            joined: Vec::new(),
            named: HashSet::new(),
            counts: Vec::new(),
            lines: Vec::new(),
        }
    }

    /// The terms of the owner's forbidden-terms list, read when the first claim needs them.
    fn terms(&mut self) -> Result<&[Term], Unjudged> {
        if self.terms.is_none() {
            let path = config::config_dir(self.env)
                .map(|base| base.join(FORBIDDEN_TERMS))
                .ok_or(Unjudged)?;
            self.terms = Some(read_terms(&path).map_err(|_| Unjudged)?);
        }
        Ok(self.terms.as_deref().unwrap_or_default())
    }

    /// `rows.check_claim`: why a claim cannot be joined to a synthesis, or `None`.
    fn claim_refusal(&mut self, claim: &str) -> Result<Option<&'static str>, Unjudged> {
        let text = py::strip(claim);
        if text.is_empty() {
            return Ok(Some("claim is empty"));
        }
        if secret_in(&[text]).is_some() {
            return Ok(Some("secret in the claim"));
        }
        let hits = term_hits(&[text], self.terms()?, None).map_err(|_| Unjudged)?;
        if hits.iter().any(|term| !term.soft) {
            return Ok(Some("forbidden term in the claim"));
        }
        if text.ends_with(':') {
            return Ok(Some("claim ends with a colon"));
        }
        if text.contains(['[', ']']) {
            return Ok(Some("claim holds brackets"));
        }
        match unit_texts(text) {
            Some(units) if units.len() == 1 => Ok(None),
            Some(_) => Ok(Some("claim is not one sentence")),
            None => Err(Unjudged),
        }
    }

    /// `_note_of_row`: the path and frontmatter of the note a row names, or why it cannot join a part.
    fn note_of_row(&mut self, row: &Row) -> Result<Result<(String, Value), String>, Unjudged> {
        let rel = match find_note(self.root, &row.note) {
            Ok(rel) => rel,
            Err(why) => return Ok(Err(why.to_owned())),
        };
        if !self.named.insert(rel.clone()) {
            return Ok(Err("named twice in the file".to_owned()));
        }
        let text = read_text(&self.root.join(&rel)).map_err(|_| Unjudged)?;
        let (meta, _, _) = split(&text).map_err(|_| Unjudged)?;
        if !matches!(meta, Value::Map(_)) {
            return Ok(Err("not a knowledge note".to_owned()));
        }
        Ok(match state_refusal(&meta) {
            Some(why) => Err(why.to_owned()),
            None => Ok((rel, meta)),
        })
    }

    /// `_read_part`: the part `target` names as it was read, or why it cannot take a note.
    fn read_part(&mut self, target: &str) -> Result<Read, Unjudged> {
        let (handle, section) = target
            .strip_prefix("s:")
            .and_then(|rest| rest.split_once('#'))
            .ok_or(Unjudged)?;
        let missing = || {
            Ok(Read::Refused(format!(
                "{target} must name an existing synthesis section: s:<handle>#<section handle>"
            )))
        };
        if !is_handle(handle) {
            return missing();
        }
        let Some((loaded, text)) = load_one(self.root, handle).map_err(|_| Unjudged)? else {
            return missing();
        };
        let mut named = loaded.sections.iter().filter(|s| s.handle == section);
        let Some(found) = named.next() else {
            return Ok(Read::Refused(format!("no section {section} in s:{handle}")));
        };
        // `_lf`: the write would not be the file as read
        if text.contains('\r') {
            return Ok(Read::Refused(format!(
                "{handle}.md has CRLF line ends: convert it to LF first"
            )));
        }
        if is_summary(&found.handle) || named.next().is_some() {
            return Ok(Read::Refused(format!(
                "the part '{}' cannot take a note",
                found.handle
            )));
        }
        self.parts.push(Part {
            rel: loaded.rel.clone(),
            original: text.into_bytes(),
            handle: loaded.handle.clone(),
            section: found.handle.clone(),
            old: found.text.clone(),
            text: found.text.clone(),
        });
        Ok(Read::Part(self.parts.len() - 1))
    }

    /// `_part_of_row`: the part a row names, read once.
    fn part_of_row(&mut self, target: &str) -> Result<Result<usize, String>, Unjudged> {
        let at = if let Some(at) = self.reads.iter().position(|(seen, _)| seen == target) {
            at
        } else {
            let read = self.read_part(target)?;
            self.reads.push((target.to_owned(), read));
            self.reads.len() - 1
        };
        Ok(match &self.reads[at].1 {
            Read::Part(index) => Ok(*index),
            Read::Refused(why) => Err(why.clone()),
        })
    }

    /// `_new_text`: the part's text after the row, or why the row cannot be applied.
    fn new_text(
        &mut self,
        row: &Row,
        index: usize,
        (claim, rel): (&str, &str),
    ) -> Result<Result<String, String>, Unjudged> {
        let (stem, target) = (handle_of(rel), format!("../{rel}"));
        let part = &self.parts[index];
        let sources = if is_listed(&part.text, &target) {
            String::new()
        } else {
            format!("\n\nSources: [{stem}]({target})")
        };
        let Action::Unit(number) = &row.action else {
            if let Some(why) = self.claim_refusal(claim)? {
                return Ok(Err(why.to_owned()));
            }
            let added = format!("{claim} [{stem}]({target}){sources}");
            return append_claim(self.root, &self.parts[index].text, &added).ok_or(Unjudged);
        };
        let count = unit_texts(&part.old).ok_or(Unjudged)?.len();
        let unit = match number.parse::<usize>() {
            Ok(unit) if unit <= count => unit,
            _ => return Ok(Err(format!("no such unit {number}"))),
        };
        // A reference can only name a note that the part's `Sources:` line lists: list it first.
        let listed = if sources.is_empty() {
            part.text.clone()
        } else {
            match append_claim(self.root, &part.text, &sources).ok_or(Unjudged)? {
                Ok(text) => text,
                Err(why) => return Ok(Err(why)),
            }
        };
        match with_reference(self.root, &listed, unit, &target).ok_or(Unjudged)? {
            Added::Refused(why) => Ok(Err(why)),
            Added::Text(new) => Ok(Ok(new)),
        }
    }

    /// `_apply_row`: the reason a row is refused, or `None` when it was applied.
    fn apply_row(&mut self, row: &Row) -> Result<Option<String>, Unjudged> {
        let (rel, meta) = match self.note_of_row(row)? {
            Ok(found) => found,
            Err(why) => return Ok(Some(why)),
        };
        let index = match self.part_of_row(&row.target)? {
            Ok(index) => index,
            Err(why) => return Ok(Some(why)),
        };
        let old = &self.parts[index].old;
        if old.is_empty() || fingerprint(old).ok_or(Unjudged)? != row.fingerprint {
            return Ok(Some("part changed since it was read".to_owned()));
        }
        let claim = claim_of(&meta);
        if claim.is_empty() {
            return Ok(Some("claim is empty".to_owned()));
        }
        match self.new_text(row, index, (&claim, &rel))? {
            Ok(new) => self.parts[index].text = new,
            Err(why) => return Ok(Some(why)),
        }
        let original = std::fs::read(self.root.join(&rel)).map_err(|_| Unjudged)?;
        self.joined.push(Joined {
            rel,
            original,
            part: index,
        });
        Ok(None)
    }

    /// `_count`: the output line of a row.
    fn count(&mut self, row: &Row, reason: Option<String>) {
        let synthesis = row.target.split('#').next().unwrap_or("").to_owned();
        let at = self
            .counts
            .iter()
            .position(|(seen, _)| *seen == synthesis)
            .unwrap_or_else(|| {
                self.counts.push((synthesis, Counts::default()));
                self.counts.len() - 1
            });
        let counts = &mut self.counts[at].1;
        if let Some(why) = reason {
            counts.refused += 1;
            self.lines.push(format!("refused\t{}\t{why}", row.note));
        } else {
            let label = match &row.action {
                Action::Append => {
                    counts.appended += 1;
                    "append".to_owned()
                }
                Action::Unit(number) => {
                    counts.referenced += 1;
                    format!("unit {number}")
                }
            };
            self.lines
                .push(format!("applied\t{}\t{}\t{label}", row.note, row.target));
        }
    }

    /// The members of a changed part that were current and get the new `part_of_hash` (`_refs_note_edits`).
    fn member_edits(&self, part: &Part) -> Result<Vec<FileChange>, Unjudged> {
        let name = format!("{}#{}", part.handle, part.section);
        member_edits(self.root, &name, (&part.old, &part.text))
    }

    /// `_changes`: the synthesis files, the members of the changed parts and the joined notes, each with its old
    /// and new bytes, in the order Python inserts them.
    fn changes(&self, today: &str) -> Result<Vec<FileChange>, Unjudged> {
        let changed: Vec<&Part> = self.parts.iter().filter(|p| p.text != p.old).collect();
        let mut files: Vec<(&str, &[u8], String)> = Vec::new();
        for part in &changed {
            let at = if let Some(at) = files.iter().position(|(rel, ..)| *rel == part.rel) {
                at
            } else {
                let text = String::from_utf8(part.original.clone()).map_err(|_| Unjudged)?;
                files.push((&part.rel, &part.original, text));
                files.len() - 1
            };
            files[at].2 =
                apply_part_text(&files[at].2, &part.section, &part.text).ok_or(Unjudged)?;
        }
        let mut out: Vec<FileChange> = files
            .into_iter()
            .map(|(rel, original, text)| FileChange {
                rel: rel.to_owned(),
                old: original.to_vec(),
                new: bumped(&text, today).into_bytes(),
            })
            .collect();
        let names: Vec<String> = changed
            .iter()
            .map(|part| format!("{}#{}", part.handle, part.section))
            .collect();
        if !names.is_empty() {
            readable_as_python_reads(self.root, &names)?;
        }
        for part in &changed {
            for edit in self.member_edits(part)? {
                upsert(&mut out, edit);
            }
        }
        for item in &self.joined {
            let part = &self.parts[item.part];
            let text = String::from_utf8(item.original.clone()).map_err(|_| Unjudged)?;
            if text.contains('\r') {
                return Err(Unjudged);
            }
            let stamp =
                note_fingerprint(&part.text, &format!("../{}", item.rel)).ok_or(Unjudged)?;
            let part_of = format!("{}#{}", part.handle, part.section);
            upsert(
                &mut out,
                FileChange {
                    rel: item.rel.clone(),
                    old: item.original.clone(),
                    new: set_part_of(&text, &part_of, &stamp)
                        .ok_or(Unjudged)?
                        .into_bytes(),
                },
            );
        }
        Ok(out)
    }
}

/// `_find_note`: the path from the store of the knowledge note `name`, or why there is none.
pub(super) fn find_note(root: &Path, name: &str) -> Result<String, &'static str> {
    match resolve_note(root, name, false) {
        Resolved::Many(_) => Err("ambiguous note"),
        Resolved::None => Err("no such note"),
        Resolved::One(_, rel) if is_knowledge_rel(&rel) => Ok(rel),
        Resolved::One(..) => Err("not a knowledge note"),
    }
}

/// `_refs_note_edits`: the members of the part `name` (`handle#section`) that were current for `old` and get the
/// `part_of_hash` of `new`, in path order.
pub(in crate::notes) fn member_edits(
    root: &Path,
    name: &str,
    (old, new): (&str, &str),
) -> Result<Vec<FileChange>, Unjudged> {
    let mut members: Vec<_> = discover_notes(root)
        .into_iter()
        .filter(|n| n.error.is_none())
        .filter(|n| matches!(get(&n.meta, "part_of"), Some(Value::Str(p)) if p == name))
        .collect();
    members.sort_by(|a, b| files::path_order(&a.rel, &b.rel));
    let mut edits = Vec::new();
    for note in members {
        let bytes = std::fs::read(root.join(&note.rel)).map_err(|_| Unjudged)?;
        let text = String::from_utf8(bytes.clone()).map_err(|_| Unjudged)?;
        let target = format!("../{}", note.rel);
        let stored = get(&note.meta, "part_of_hash");
        let stamp = note_fingerprint(new, &target).ok_or(Unjudged)?;
        let current = is_current(stored, old, &target).ok_or(Unjudged)?;
        if current && stored != Some(&Value::Str(stamp.clone())) {
            let edited =
                set_field(&text, "part_of_hash", Some(&Value::Str(stamp))).map_err(|_| Unjudged)?;
            edits.push(FileChange {
                rel: note.rel,
                old: bytes,
                new: edited.into_bytes(),
            });
        }
    }
    Ok(edits)
}

/// A dict assignment: the change replaces the one of the same file, keeping its place, else goes last.
pub(in crate::notes) fn upsert(changes: &mut Vec<FileChange>, change: FileChange) {
    match changes.iter_mut().find(|c| c.rel == change.rel) {
        Some(seen) => *seen = change,
        None => changes.push(change),
    }
}

/// Python reads a note for `_part_of_notes` as bytes, `discover_notes` as text with LF ends and no byte order
/// mark: a store with a note that differs in either is Python's.
pub(in crate::notes) fn plain_notes(root: &Path) -> Result<(), Unjudged> {
    for (_, path, _) in note_files(root) {
        let bytes = std::fs::read(&path).map_err(|_| Unjudged)?;
        if bytes.contains(&b'\r') || bytes.starts_with(&BOM) {
            return Err(Unjudged);
        }
    }
    Ok(())
}

/// What [`plain_notes`] guards, for the parts a run changes: Python reads each note for `_part_of_notes` as bytes
/// while `discover_notes` reads LF text; a note that starts with a byte order mark is not judged here (hands over). A note with a carriage
/// return differs only when it could be a member of a changed part, whose `part_of` is then written in it:
/// literally, or through an escape (a backslash), so a note with neither is no member for either reader.
fn readable_as_python_reads(root: &Path, parts: &[String]) -> Result<(), Unjudged> {
    for (_, path, _) in note_files(root) {
        let bytes = std::fs::read(&path).map_err(|_| Unjudged)?;
        if bytes.starts_with(&BOM) {
            return Err(Unjudged);
        }
        if bytes.contains(&b'\r')
            && let Ok(text) = std::str::from_utf8(&bytes)
            && (text.contains('\\') || parts.iter().any(|part| text.contains(part.as_str())))
        {
            return Err(Unjudged);
        }
    }
    Ok(())
}

/// `integrate_changes`: the plan, or [`Unjudged`].
pub(super) fn plan(root: &Path, rows: &[Row], env: &Env, today: &str) -> Result<Plan, Unjudged> {
    let mut build = Build::new(root, env);
    for row in rows {
        let reason = build.apply_row(row)?;
        build.count(row, reason);
    }
    let summary: Vec<String> = build
        .counts
        .iter()
        .map(|(handle, c)| {
            format!(
                "{handle}: appended {}, referenced {}, refused {}",
                c.appended, c.referenced, c.refused
            )
        })
        .collect();
    let changes = build.changes(today)?;
    let mut lines = build.lines;
    lines.extend(summary);
    Ok(Plan {
        changes,
        lines,
        applied: build.joined.len(),
    })
}
