//! `mem curate --notes` (`commands/curate.py`: `_curate_notes` and its helpers): the queue of the knowledge notes.
//!
//! Read, decide, print; nothing is written. Every shape this port does not word like Python (a synthesis or
//! topic file that does not load cleanly, a note whose fields hold odd types, a part whose stamp needs the unit
//! parser) is the [`Outcome::Defer`] of the call, settled before anything is printed.

mod same;

use super::check::fields::disputed_ok;
use super::meta::get;
use super::resolve::handle;
use super::split::find::{Part, find};
use super::synthesis::{Loaded, is_current, is_summary, load};

mod current;
use super::topics::{Topics, TopicsError};
use super::{Note, discover_notes};
use crate::files::code_points;
use crate::memories::{Outcome, defer_unported, done};
use crate::py::squash;
use crate::yaml::{Value, python::str_of};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Distinct topics with this many notes and no synthesis are listed (`TOPIC_CROWD`).
const TOPIC_CROWD: usize = 8;
/// Of them, knowledge notes not yet part of any synthesis (`TOPIC_LOOSE`).
const TOPIC_LOOSE: usize = 5;

/// `_flat(str(meta.get(key, "")))`: the field as one line of words.
fn text_of(note: &Note, key: &str) -> String {
    get(&note.meta, key).map_or_else(String::new, str_of)
}

fn flat(note: &Note, key: &str) -> String {
    squash(&text_of(note, key))
}

/// A knowledge or literature note whose fields hold shapes Python reads in a way this port does not.
fn odd_shape(note: &Note) -> bool {
    let topics = match get(&note.meta, "topics") {
        None => false,
        Some(Value::List(items)) => items
            .iter()
            .any(|t| matches!(t, Value::List(_) | Value::Map(_))),
        Some(_) => true,
    };
    let part = !matches!(
        get(&note.meta, "part_of"),
        None | Some(Value::Null | Value::Str(_))
    );
    let distinct = !matches!(
        get(&note.meta, "distinct_from"),
        None | Some(Value::Null | Value::List(_))
    );
    topics || part || distinct
}

fn topics_of(note: &Note) -> Vec<&str> {
    match get(&note.meta, "topics") {
        Some(Value::List(items)) => items
            .iter()
            .filter_map(|t| match t {
                Value::Str(s) => Some(s.as_str()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The topics a note was filed under (`_own_topics`).
fn own_topics<'a>(known: &Topics, note: &'a Note) -> Vec<&'a str> {
    known.leaves(&topics_of(note))
}

fn is_live(note: &Note) -> bool {
    note.error.is_none()
        && matches!(note.meta, Value::Map(_))
        && matches!(get(&note.meta, "superseded_by"), None | Some(Value::Null))
}

/// The three blocks that come from reading each note.
#[derive(Default)]
struct Queues {
    disputed: Vec<String>,
    unattached: Vec<String>,
    stale: Vec<String>,
}

impl Queues {
    fn blocks(self) -> Vec<String> {
        let mut out = Vec::new();
        let heads = [
            (
                self.disputed,
                "notes disputed by a source (decide: correct the note with mem note edit, or mem note dispute <note> --clear)",
            ),
            (
                self.unattached,
                "notes on a topic that has a synthesis, not yet part of it (add what the note says to a part with mem synthesis append or add, then: mem synthesis attach <note> s:<h>#<section>)",
            ),
            (
                self.stale,
                "notes older than their section (rewrite the note from the section: mem show s:<h>#<section>)",
            ),
        ];
        for (lines, head) in heads {
            if !lines.is_empty() {
                out.push(head.to_owned());
                out.extend(lines);
            }
        }
        out
    }
}

/// `_curate_notes_file`: sorts one knowledge note into the queues.
fn sort_note(
    note: &Note,
    library: &[Loaded],
    known: &Topics,
    queues: &mut Queues,
) -> Result<(), Outcome> {
    if note.kind != "knowledge" || note.error.is_some() || !matches!(note.meta, Value::Map(_)) {
        return Ok(());
    }
    let name = handle(&note.rel);
    if get(&note.meta, "disputed").is_some_and(disputed_ok) {
        let source = get(&note.meta, "disputed")
            .and_then(|v| match v {
                Value::List(entries) => entries.first(),
                _ => None,
            })
            .and_then(|entry| get(entry, "source"))
            .map_or_else(String::new, str_of);
        queues.disputed.push(format!(
            "  {name}  {}  (source: {source})",
            flat(note, "claim")
        ));
    }
    let Some(Value::Str(part)) = get(&note.meta, "part_of") else {
        let own = own_topics(known, note);
        let covering: Vec<String> = library
            .iter()
            .filter(|s| s.topics.iter().any(|t| own.contains(&t.as_str())))
            .map(|s| format!("s:{}", s.handle))
            .collect();
        if !covering.is_empty() {
            queues.unattached.push(format!(
                "  {name}  \u{2192}  {}  {}",
                covering.join(", "),
                flat(note, "claim")
            ));
        }
        return Ok(());
    };
    let (syn, section) = part.split_once('#').unwrap_or((part, ""));
    let found = library
        .iter()
        .find(|s| s.handle == syn)
        .and_then(|s| s.sections.iter().find(|p| p.handle == section));
    if let Some(found) = found {
        // the unit parser first, as Python; for a part it does not judge (a backtick, a non-ASCII character, ...),
        // the judge that needs no units still answers a part without links
        let stored = get(&note.meta, "part_of_hash");
        let target = format!("../{}", note.rel);
        let Some(current) = is_current(stored, &found.text, &target)
            .or_else(|| current::is_current(stored, &found.text))
        else {
            return defer_unported("a part stamp that needs the unit parser");
        };
        if !current {
            queues.stale.push(format!("  {name}  s:{syn}#{section}"));
        }
    }
    Ok(())
}

/// `_curate_notes_crowded`: the topics with many notes and no synthesis.
fn crowded(live: &[&Note], library: &[Loaded], known: &Topics) -> Vec<String> {
    let covered: BTreeSet<&str> = library
        .iter()
        .flat_map(|s| s.topics.iter().map(String::as_str))
        .collect();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut loose: BTreeMap<&str, usize> = BTreeMap::new();
    for note in live {
        if !matches!(note.kind, "knowledge" | "literature") {
            continue;
        }
        let own = own_topics(known, note);
        let unattached = match get(&note.meta, "part_of") {
            Some(Value::Str(part)) => part.is_empty(),
            _ => true,
        };
        for topic in own {
            *counts.entry(topic).or_default() += 1;
            if note.kind == "knowledge" && unattached {
                *loose.entry(topic).or_default() += 1;
            }
        }
    }
    let mut listed: Vec<(&str, usize)> = counts
        .into_iter()
        .filter(|(t, c)| {
            *c >= TOPIC_CROWD
                && !covered.contains(t)
                && loose.get(t).copied().unwrap_or(0) >= TOPIC_LOOSE
        })
        .collect();
    listed.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| code_points(a.0).cmp(code_points(b.0)))
    });
    if listed.is_empty() {
        return Vec::new();
    }
    let mut out = vec![format!(
        "topics with {TOPIC_CROWD} notes or more and no synthesis (mem synthesis new)"
    )];
    out.extend(listed.into_iter().map(|(t, c)| format!("  {t}  {c} notes")));
    out
}

/// The `synthesis split candidates` block.
fn candidates(live: &[&Note], library: &[Loaded], known: &Topics) -> Vec<String> {
    let parts: Vec<Part> = library
        .iter()
        .flat_map(|s| {
            s.sections
                .iter()
                .filter(|p| !is_summary(&p.handle))
                .map(|p| Part {
                    name: format!("{}#{}", s.handle, p.handle),
                    topics: &s.topics,
                })
        })
        .collect();
    let owned: Vec<Note> = live.iter().map(|n| (*n).clone()).collect();
    let found = find(&owned, &parts, known);
    if found.is_empty() {
        return Vec::new();
    }
    let mut out = vec!["synthesis split candidates".to_owned()];
    out.extend(
        found
            .iter()
            .map(|c| format!("  s:{}  {}  {} notes", c.part, c.topic, c.notes.len())),
    );
    out
}

/// Runs `mem curate --notes` over the store at `root`.
#[must_use]
pub fn curate_notes(root: &Path) -> Outcome {
    match report(root) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn report(root: &Path) -> Result<Outcome, Outcome> {
    let Ok(library) = load(root) else {
        return defer_unported("a synthesis that does not load cleanly");
    };
    let known = match Topics::load(root) {
        Ok(known) => known,
        Err(TopicsError::Message(_)) => Topics::default(),
        Err(TopicsError::Unsupported) => return defer_unported("a topics file only Python reads"),
    };
    let notes = discover_notes(root);
    if notes
        .iter()
        .any(|n| n.error.is_none() && matches!(n.kind, "knowledge" | "literature") && odd_shape(n))
    {
        return defer_unported("a note whose fields hold odd types");
    }
    let mut queues = Queues::default();
    for note in &notes {
        sort_note(note, &library, &known, &mut queues)?;
    }
    let mut out = queues.blocks();
    let live: Vec<&Note> = notes.iter().filter(|n| is_live(n)).collect();
    out.extend(same::block(&live));
    out.extend(crowded(&live, &library, &known));
    out.extend(candidates(&live, &library, &known));
    let stdout = if out.is_empty() {
        String::new()
    } else {
        format!("{}\n", out.join("\n"))
    };
    Ok(done(stdout, String::new(), 0))
}

#[cfg(test)]
mod tests;
