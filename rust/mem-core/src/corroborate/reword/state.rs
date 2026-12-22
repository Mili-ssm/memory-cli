//! The rewording's state: `{"lessons": {<key>: {"version", "count", "spent"}}, ...}`, read as Python reads it and
//! shared with it through a file.

use super::super::Item;
use super::REWORD_ATTEMPTS;
use crate::memories::{Memory, Scope, fill_key, version_list};
use crate::py::json::value::PyValue;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::path::Path;

/// The key of a lesson in the rewording's state: the fill's, one per lesson.
#[must_use]
pub fn reword_key(project_key: Option<&str>, handle: &str) -> String {
    fill_key(project_key, handle)
}

/// The count an entry holds for `version`; an entry of another version or of an odd shape holds none.
fn count(entry: Option<&PyValue>, version: &str) -> i128 {
    let Some(entry) = entry.filter(|e| is_of(e, version)) else {
        return 0;
    };
    match entry.get("count") {
        Some(PyValue::Int(n)) => *n,
        _ => 0,
    }
}

fn is_of(entry: &PyValue, version: &str) -> bool {
    matches!(entry.get("version"), Some(PyValue::Str(v)) if v == version)
}

fn is_spent(entry: &PyValue) -> bool {
    entry.get("spent") == Some(&PyValue::Bool(true))
}

/// The refusals the state counts for `version` of the lesson `key`.
pub(super) fn refused(state: &PyValue, key: &str, version: &str) -> i128 {
    count(
        state.get("lessons").and_then(|lessons| lessons.get(key)),
        version,
    )
}

/// Whether the state holds the version as spent, or refused as often as the step allows.
pub(super) fn done_with(state: &PyValue, key: &str, version: &str) -> bool {
    let entry = state.get("lessons").and_then(|lessons| lessons.get(key));
    entry.is_some_and(|e| is_of(e, version) && is_spent(e))
        || count(entry, version) >= REWORD_ATTEMPTS
}

fn entry(version: &str, count: i128, spent: bool) -> PyValue {
    PyValue::Dict(vec![
        ("version".to_owned(), PyValue::Str(version.to_owned())),
        ("count".to_owned(), PyValue::Int(count)),
        ("spent".to_owned(), PyValue::Bool(spent)),
    ])
}

/// The state key of a lesson: its project is `known[id]`, else the folder above its `.memory/`.
fn key_of<S: BuildHasher>(
    m: &Memory,
    id: &str,
    known: &HashMap<&str, Option<&Path>, S>,
    project_key: &mut impl FnMut(&Path) -> String,
) -> String {
    let folder = match known.get(id) {
        Some(folder) => *folder,
        None if m.scope == Scope::Global => None,
        None => m
            .path
            .as_deref()
            .and_then(Path::parent)
            .and_then(Path::parent),
    };
    reword_key(folder.map(project_key).as_deref(), &m.handle)
}

/// The entries of `lessons` that are objects.
fn held_lessons(state: &PyValue) -> Vec<(String, PyValue)> {
    let Some(PyValue::Dict(lessons)) = state.get("lessons") else {
        return Vec::new();
    };
    lessons
        .iter()
        .filter(|(_, v)| matches!(v, PyValue::Dict(_)))
        .cloned()
        .collect()
}

/// Puts `value` under `key`, in the place the key already has.
fn put(lessons: &mut Vec<(String, PyValue)>, key: String, value: PyValue) {
    match lessons.iter_mut().find(|(held, _)| *held == key) {
        Some((_, held)) => *held = value,
        None => lessons.push((key, value)),
    }
}

/// The state once the step has run, and the ids to give up on: `written` spends the version it was written from; a
/// refusal or a missing proposal (an id `outcome` lacks) counts an attempt against the present version; `changed` and
/// `failed_edit` change nothing. `known` maps an id to its project's folder; `project_key` names a folder.
#[must_use]
pub fn reword_state_after<S: BuildHasher>(
    state: &PyValue,
    items: &[Item<'_>],
    outcome: &[(String, &str)],
    known: &HashMap<&str, Option<&Path>, S>,
    mut project_key: impl FnMut(&Path) -> String,
) -> (PyValue, Vec<String>) {
    let mut lessons = held_lessons(state);
    let mut giveup = Vec::new();
    for (id, m) in items {
        let word = outcome
            .iter()
            .find(|(held, _)| held == id)
            .map_or("no_proposal", |(_, word)| word);
        let versions = version_list(m);
        let Some((on, _)) = versions.last() else {
            continue;
        };
        if word == "changed" || word == "failed_edit" {
            continue;
        }
        let key = key_of(m, id, known, &mut project_key);
        let held = lessons.iter().find(|(k, _)| *k == key).map(|(_, v)| v);
        let (tried, spent) = (count(held, on), held.is_some_and(is_spent));
        let next = if word == "written" {
            entry(on, tried, true)
        } else {
            let tried = tried.saturating_add(1);
            if tried >= REWORD_ATTEMPTS {
                giveup.push(id.clone());
            }
            entry(on, tried, spent)
        };
        put(&mut lessons, key, next);
    }
    let mut out = match state {
        PyValue::Dict(pairs) => pairs
            .iter()
            .filter(|(k, _)| k != "lessons")
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    put(&mut out, "lessons".to_owned(), PyValue::Dict(lessons));
    (PyValue::Dict(out), giveup)
}
