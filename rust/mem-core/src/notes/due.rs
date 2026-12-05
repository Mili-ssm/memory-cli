//! The notes due for review: llm knowledge notes not updated within a year, and llm web literature not read
//! within half a year (`notes/due.py`: `due_counts`, `_retest_lines`, `_reread_lines`; `notes/note.py`:
//! `load_topics`, `ancestors`, `descendants`, `root_of`).

use super::Note;
use super::discover::{discover_notes, read_text};
use crate::files;
use crate::py::{epoch_days, iso_date};
use crate::yaml::{self, Profile, Value};
use std::collections::HashSet;
use std::path::Path;

const MODEL_SPECIFIC_ROOT: &str = "llm";
const RETEST_DAYS: i64 = 365;
const REREAD_DAYS: i64 = 182;

type Topics = [(Value, Value)];

fn get<'a>(map: &'a [(Value, Value)], key: &str) -> Option<&'a Value> {
    map.iter()
        .find_map(|(k, v)| matches!(k, Value::Str(s) if s == key).then_some(v))
}

fn parent<'a>(topics: &'a Topics, id: &str) -> Option<&'a str> {
    match get(topics, id) {
        Some(Value::Map(entry)) => match get(entry, "parent") {
            Some(Value::Str(parent)) => Some(parent),
            _ => None,
        },
        _ => None,
    }
}

/// `ancestors`: the known parents of `id`, nearest first; an unknown or non-text parent and a cycle end the walk.
fn ancestors<'a>(topics: &'a Topics, id: &'a str) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut seen = HashSet::from([id]);
    let mut current = parent(topics, id);
    while let Some(next) = current
        && get(topics, next).is_some()
        && !seen.contains(next)
    {
        found.push(next);
        seen.insert(next);
        current = parent(topics, next);
    }
    found
}

/// `load_topics`: the mapping of `topics.yaml`, or `None` when the file is missing, unreadable or not a mapping.
fn load_topics(root: &Path) -> Option<Vec<(Value, Value)>> {
    let path = root.join("topics.yaml");
    if !files::is_file(&path) {
        return None;
    }
    match yaml::load(&read_text(&path).ok()?, Profile::Hub) {
        Ok(Value::Map(topics)) => Some(topics),
        _ => None,
    }
}

fn text<'a>(map: &'a [(Value, Value)], key: &str) -> Option<&'a str> {
    match get(map, key) {
        Some(Value::Str(s)) => Some(s),
        _ => None,
    }
}

/// `_iso_date` of a text: days since the epoch of a `YYYY-MM-DD` that is a real date.
fn iso_days(value: &str) -> Option<i64> {
    let shaped = value.len() == 10
        && value.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    shaped
        .then(|| iso_date(value).ok())
        .flatten()
        .and_then(|d| epoch_days(&d))
}

/// Whether `note` is a note of `kind` under `home` that lists a topic of `scope`, with the day of its `field`.
fn due_day(note: &Note, kind: &str, home: &str, scope: &HashSet<&str>, field: &str) -> Option<i64> {
    let Value::Map(meta) = &note.meta else {
        return None;
    };
    if note.kind != kind || note.error.is_some() || !note.rel.starts_with(home) {
        return None;
    }
    let Some(Value::List(listed)) = get(meta, "topics") else {
        return None;
    };
    let day = iso_days(text(meta, field)?)?;
    listed
        .iter()
        .any(|t| matches!(t, Value::Str(s) if scope.contains(s.as_str())))
        .then_some(day)
}

/// `due_counts`: (notes to re-test, notes to re-read) from one scan of the notes below `root`.
#[must_use]
pub fn due_counts(root: &Path, today: &str) -> (usize, usize) {
    let Some(topics) = load_topics(root) else {
        return (0, 0);
    };
    if get(&topics, MODEL_SPECIFIC_ROOT).is_none() {
        return (0, 0);
    }
    let Some(today) = epoch_days(today) else {
        return (0, 0);
    };
    let mut scope: HashSet<&str> = HashSet::from([MODEL_SPECIFIC_ROOT]);
    for (key, _) in &topics {
        if let Value::Str(id) = key
            && ancestors(&topics, id).contains(&MODEL_SPECIFIC_ROOT)
        {
            scope.insert(id);
        }
    }
    let domain = ancestors(&topics, MODEL_SPECIFIC_ROOT)
        .last()
        .copied()
        .unwrap_or(MODEL_SPECIFIC_ROOT);
    let knowledge = format!("knowledge/{domain}/");
    let literature = format!("literature/{domain}/");
    let (mut retests, mut rereads) = (0, 0);
    for note in discover_notes(root) {
        if due_day(&note, "knowledge", &knowledge, &scope, "updated")
            .is_some_and(|day| today - day > RETEST_DAYS)
        {
            retests += 1;
        }
        if let Value::Map(meta) = &note.meta
            && text(meta, "kind") == Some("web")
            && due_day(&note, "literature", &literature, &scope, "added")
                .is_some_and(|day| today - day > REREAD_DAYS)
        {
            rereads += 1;
        }
    }
    (retests, rereads)
}
