//! `mem synthesis integrate --candidates` (`commands/integrate.py` `candidates`): per synthesis, the loose knowledge
//! notes its topics cover and its parts with their units, as one line of JSON. It reads and never writes.
//!
//! Native when every part of a synthesis that lists notes reads as Python reads it (`synthesis/units.rs`); a note or
//! synthesis that does not load is skipped as Python skips it, and a `topics` value that cannot be iterated is the
//! refusal Python dies of (exit 2). Any other store is [`Outcome::Defer`], decided before anything is printed.

mod apply;
mod plan;
pub(crate) mod rows;
mod stamps;

pub use self::apply::{Request as IntegrateRowsRequest, integrate_rows};
pub(in crate::notes) use self::plan::{member_edits, plain_notes};
pub use self::stamps::{BadLog, Stamps, integrate_stamps};
use super::meta::get;
use super::synthesis::{Entry, Loaded, entries, fingerprint, is_summary, short_digest, unit_texts};
use super::topics::{Topics, TopicsError};
use super::{Note, discover_notes};
use crate::memories::{Outcome, defer_unported, done};
use crate::py;
use crate::yaml::Value;
use std::fmt::Write;
use std::path::Path;

/// A knowledge note a part can take: its handle, its claim on one line and its own topics.
struct Loose<'a> {
    note: &'a Note,
    handle: &'a str,
    claim: String,
    own: Vec<String>,
}

/// `_flat`: the words of the text joined by single spaces.
fn flat(text: &str) -> String {
    text.split(py::is_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `_is_knowledge_rel`: `knowledge/<topic>/<name>.md`, not a README, no hidden component.
fn is_knowledge_rel(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    parts.len() == 3
        && parts[0] == "knowledge"
        && parts[2] != "README.md"
        && !parts.iter().any(|part| part.starts_with('.'))
}

/// `note_files._handle` of a knowledge note: the file stem.
fn handle_of(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.strip_suffix(".md").unwrap_or(name)
}

/// What `[t for t in meta.get("topics", []) if isinstance(t, str)]` gives: the text items of a list, the characters
/// of a text, the text keys of a mapping, or no topics without the key. A value that cannot be iterated is the
/// `TypeError` Python dies of: the name of its type is the `Err`.
fn topics_of(meta: &Value) -> Result<Vec<&str>, &'static str> {
    fn texts<'a>(items: impl Iterator<Item = &'a Value>) -> Vec<&'a str> {
        items
            .filter_map(|item| match item {
                Value::Str(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
    match get(meta, "topics") {
        None => Ok(Vec::new()),
        Some(Value::List(items)) => Ok(texts(items.iter())),
        Some(Value::Map(pairs)) => Ok(texts(pairs.iter().map(|(key, _)| key))),
        Some(Value::Str(text)) => Ok(text
            .char_indices()
            .map(|(at, c)| &text[at..at + c.len_utf8()])
            .collect()),
        Some(Value::Null) => Err("NoneType"),
        Some(Value::Bool(_)) => Err("bool"),
        Some(Value::Int(_)) => Err("int"),
        Some(Value::Float(_)) => Err("float"),
        Some(Value::Date(_)) => Err("datetime.date"),
        Some(Value::DateTime { .. }) => Err("datetime.datetime"),
    }
}

/// `_loose_notes`: the knowledge notes that are part of no synthesis, superseded or disputed, with their own topics,
/// sorted by handle. `Err` for a note this port does not read as Python does.
fn loose_notes<'a>(notes: &'a [Note], known: &Topics) -> Result<Vec<Loose<'a>>, Outcome> {
    let mut found = Vec::new();
    for note in notes.iter().filter(|note| note.kind == "knowledge") {
        if note.error.is_some() || !matches!(note.meta, Value::Map(_)) {
            continue;
        }
        let refused = ["part_of", "superseded_by", "disputed"]
            .iter()
            .any(|key| get(&note.meta, key).is_some_and(|value| *value != Value::Null));
        let claim = match get(&note.meta, "claim") {
            Some(Value::Str(text)) => flat(text),
            _ => String::new(),
        };
        if refused || claim.is_empty() || !is_knowledge_rel(&note.rel) {
            continue;
        }
        let topics = topics_of(&note.meta).map_err(|kind| {
            done(
                String::new(),
                format!("mem: '{kind}' object is not iterable\n"),
                2,
            )
        })?;
        found.push(Loose {
            note,
            handle: handle_of(&note.rel),
            claim,
            own: known
                .leaves(&topics)
                .into_iter()
                .map(str::to_owned)
                .collect(),
        });
    }
    found.sort_by(|a, b| a.handle.cmp(b.handle));
    Ok(found)
}

fn string(text: &str) -> String {
    serde_json::to_string(text).expect("a string serializes")
}

/// The first ten hex digits of the SHA-256 of the note's file.
fn digest(root: &Path, note: &Note) -> Result<String, Outcome> {
    let bytes = std::fs::read(root.join(&note.rel))
        .or_else(|_| defer_unported("a note that cannot be read"))?;
    Ok(short_digest(&bytes))
}

/// `_candidate_parts` as JSON: the parts that are not the summary and whose handle is unique.
fn parts_json(syn: &Loaded) -> Result<String, Outcome> {
    let mut parts = Vec::new();
    for section in &syn.sections {
        let unique = syn
            .sections
            .iter()
            .filter(|s| s.handle == section.handle)
            .count()
            == 1;
        if is_summary(&section.handle) || !unique {
            continue;
        }
        let (Some(print), Some(units)) = (fingerprint(&section.text), unit_texts(&section.text))
        else {
            return defer_unported("a part the units parser does not read as Python does");
        };
        let units: Vec<String> = units
            .iter()
            .enumerate()
            .map(|(i, text)| format!("{{\"n\": {}, \"text\": {}}}", i + 1, string(text)))
            .collect();
        parts.push(format!(
            "{{\"section\": {}, \"fingerprint\": {}, \"units\": [{}]}}",
            string(&section.handle),
            string(&print),
            units.join(", ")
        ));
    }
    Ok(format!("[{}]", parts.join(", ")))
}

fn candidates_json(root: &Path) -> Result<String, Outcome> {
    let known = match Topics::load(root) {
        Ok(known) => known,
        Err(TopicsError::Message(_)) => Topics::default(),
        Err(TopicsError::Unsupported) => return defer_unported("topics Python words itself"),
    };
    let notes = discover_notes(root);
    let loose = loose_notes(&notes, &known)?;
    let syntheses: Vec<Loaded> = entries(root)
        .or_else(|_| defer_unported("a synthesis that does not load as Python reads it"))?
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Loaded(loaded) => Some(loaded),
            Entry::Broken { .. } => None,
        })
        .collect();
    let mut taken: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for syn in &syntheses {
        let mine: Vec<&Loose> = loose
            .iter()
            .filter(|l| {
                !taken.contains(&l.note.rel.as_str())
                    && l.own.iter().any(|t| syn.topics.contains(t))
            })
            .collect();
        taken.extend(mine.iter().map(|l| l.note.rel.as_str()));
        if mine.is_empty() {
            continue;
        }
        let mut listed = Vec::new();
        for l in mine {
            listed.push(format!(
                "{{\"handle\": {}, \"claim\": {}, \"digest\": {}}}",
                string(l.handle),
                string(&l.claim),
                string(&digest(root, l.note)?)
            ));
        }
        let mut item = String::new();
        let _ = write!(
            item,
            "{{\"synthesis\": {}, \"notes\": [{}], \"parts\": {}}}",
            string(&syn.handle),
            listed.join(", "),
            parts_json(syn)?
        );
        out.push(item);
    }
    Ok(format!("[{}]", out.join(", ")))
}

/// The answer of `mem synthesis integrate --candidates` for the store at `root`.
#[must_use]
pub fn candidates(root: &Path) -> Outcome {
    match candidates_json(root) {
        Ok(json) => done(format!("{json}\n"), String::new(), 0),
        Err(outcome) => outcome,
    }
}

#[cfg(test)]
mod tests {
    use super::topics_of;
    use crate::yaml::Value;

    fn meta(topics: Value) -> Value {
        Value::Map(vec![(Value::Str("topics".to_owned()), topics)])
    }

    #[test]
    fn topics_are_read_as_python_iterates_them() {
        let text = |t: &str| Value::Str(t.to_owned());
        assert_eq!(topics_of(&Value::Map(Vec::new())), Ok(Vec::new()));
        assert_eq!(
            topics_of(&meta(Value::List(vec![text("a"), Value::Int("1".into())]))),
            Ok(vec!["a"])
        );
        assert_eq!(
            topics_of(&meta(text("ab\u{e9}"))),
            Ok(vec!["a", "b", "\u{e9}"])
        );
        assert_eq!(
            topics_of(&meta(Value::Map(vec![
                (text("k"), Value::Null),
                (Value::Int("2".into()), Value::Null)
            ]))),
            Ok(vec!["k"])
        );
        assert_eq!(topics_of(&meta(Value::Null)), Err("NoneType"));
        assert_eq!(topics_of(&meta(Value::Bool(true))), Err("bool"));
    }
}
