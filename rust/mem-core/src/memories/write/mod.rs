//! Writing a memory: the Rust twin of `memories/write.py::update` and `memories/journal.py::log_before`.
//!
//! Only the write core is here: callers (the commands) take the write lock around load, apply and write
//! (`platform::write_lock`), call [`log_before`] before the first change of an action and [`update`] once per
//! write, as Python's `_confirm_observe` does (up to three, each reading the file again, never merged).
//!
//! The record is the frontmatter mapping as loaded: keys keep their place, a new key goes last, a date a caller
//! sets is written as the quoted string `'2026-12-06'` and a date left alone as the bare date it was. Parity is
//! semantic (owner, Task 6b): the written YAML loads back to the same types in the same key order; the bytes
//! match for the shapes the engine writes and differ only where `yaml::dump` documents it.

mod journal;

pub use journal::log_before;

use super::load::{read, stem};
use super::sightings::version;
use super::{Memory, Scope};
use crate::files::{self, MAX_FILE_BYTES};
use crate::frontmatter;
use crate::platform::safe_io;
use crate::py::PyError;
use crate::yaml::{self, Layout, Profile, Value};
use std::fmt;

/// One frontmatter change in the order given: the key and its new value, `None` to remove the key. The reserved
/// key `body` replaces the body instead. A [`Value::Date`] is written as its ISO string, as Python does for a
/// `datetime.date`.
pub type Changes = [(String, Option<Value>)];

/// Why [`update`] did not write.
#[derive(Debug)]
pub enum UpdateError {
    /// Python's exception for the read or the frontmatter (no block, not a mapping, bad YAML, too large).
    Python(PyError),
    /// The file could not be written.
    Io(std::io::Error),
    /// Python writes something this port does not: the caller hands the call to it.
    OnlyPython(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UpdateError::Python(error) => f.write_str(&error.text()),
            UpdateError::Io(error) => error.fmt(f),
            UpdateError::OnlyPython(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for UpdateError {}

fn scope_of(memory: &Memory) -> Scope {
    if memory.scope == "project" {
        Scope::Project
    } else {
        Scope::Global
    }
}

fn is_key(key: &Value, name: &str) -> bool {
    matches!(key, Value::Str(text) if text == name)
}

fn set(meta: &mut Vec<(Value, Value)>, name: &str, value: Value) {
    match meta.iter_mut().find(|(key, _)| is_key(key, name)) {
        Some((_, slot)) => *slot = value,
        None => meta.push((Value::Str(name.to_owned()), value)),
    }
}

fn written(value: &Value) -> Value {
    match value {
        Value::Date(day) => Value::Str(day.clone()),
        other => other.clone(),
    }
}

/// `version_list(current)` as (date, text): the versions in file order; a lesson written before versions existed
/// reads as one version dated `released`, or `created`.
fn version_list(current: &Memory) -> Vec<(String, String)> {
    let found: Vec<(String, String)> = current
        .versions
        .iter()
        .filter_map(|entry| version(entry).map(|(on, text)| (on, text.to_owned())))
        .collect();
    if !found.is_empty() {
        return found;
    }
    let on = current.released.as_ref().or(current.created.as_ref());
    match (&current.short, on) {
        (Some(short), Some(on)) => vec![(on.clone(), short.clone())],
        _ => Vec::new(),
    }
}

/// The `versions` entries after the short form changes to `new` today: one version a day, the newest text last.
fn versions_with(current: &Memory, today: &str, new: &str) -> Value {
    let mut all: Vec<(String, String)> = version_list(current)
        .into_iter()
        .filter(|(on, _)| on != today)
        .collect();
    all.push((today.to_owned(), new.to_owned()));
    all.sort_by(|a, b| a.0.cmp(&b.0)); // stable, as Python's `sorted(key=...)`
    Value::List(
        all.into_iter()
            .map(|(on, text)| Value::Str(format!("{on} {text}")))
            .collect(),
    )
}

/// The mark follows the date, as `_render` writes it: `valid_until_set` moves to just after `valid_until`.
fn mark_after_date(meta: &mut Vec<(Value, Value)>) {
    let has = |name: &str| meta.iter().any(|(key, _)| is_key(key, name));
    if !(has("valid_until_set") && has("valid_until")) {
        return;
    }
    let at = meta
        .iter()
        .position(|(key, _)| is_key(key, "valid_until_set"))
        .expect("checked above");
    let mark = meta.remove(at);
    let date = meta
        .iter()
        .position(|(key, _)| is_key(key, "valid_until"))
        .expect("checked above");
    meta.insert(date + 1, mark);
}

fn apply(
    memory: &Memory,
    today: &str,
    changes: &Changes,
    text: &str,
) -> Result<String, UpdateError> {
    let parts = frontmatter::split(text)
        .ok_or_else(|| UpdateError::Python(PyError::value("no YAML frontmatter")))?;
    let loaded = yaml::load(&parts.head(), Profile::Safe)
        .map_err(|e| UpdateError::Python(PyError::new("YAMLError", e.to_string())))?;
    let Value::Map(mut meta) = loaded else {
        return Err(UpdateError::Python(PyError::value(
            "frontmatter is not a mapping",
        )));
    };
    let mut body = parts.body.to_owned();
    let mut keys = Vec::new();
    for (key, value) in changes {
        match (key.as_str(), value) {
            ("body", Some(Value::Str(text))) => body.clone_from(text),
            ("body", _) => {
                return Err(UpdateError::OnlyPython(
                    "a body that is not text is not written by this port".into(),
                ));
            }
            _ => keys.push((key, value)),
        }
    }
    let new_short = keys
        .iter()
        .find(|(key, _)| *key == "short")
        .and_then(|(_, value)| value.as_ref());
    if let Some(short) = new_short {
        let Value::Str(short) = short else {
            return Err(UpdateError::OnlyPython(
                "a short form that is not text is not written by this port".into(),
            ));
        };
        let current = reparsed(memory)?;
        if current.short.as_deref() != Some(short) {
            set(&mut meta, "versions", versions_with(&current, today, short));
        }
    }
    for (key, value) in keys {
        match value {
            None => meta.retain(|(existing, _)| !is_key(existing, key)),
            Some(value) => set(&mut meta, key, written(value)),
        }
    }
    mark_after_date(&mut meta);
    let head = yaml::dump(&Value::Map(meta), Layout::Block)
        .map_err(|e| UpdateError::OnlyPython(e.to_string()))?;
    Ok(frontmatter::join(&head, &body, Some(&parts)))
}

/// `_parse(memory.path, memory.scope)`: the memory as its file reads now.
fn reparsed(memory: &Memory) -> Result<Memory, UpdateError> {
    let path = memory
        .path
        .as_deref()
        .ok_or_else(|| UpdateError::Python(PyError::new("ValueError", "the memory has no file")))?;
    let handle = path
        .file_name()
        .map(|name| stem(&name.to_string_lossy()).to_owned())
        .unwrap_or_default();
    Ok(read(path, scope_of(memory), &handle))
}

/// Whether this port can rewrite the memory's file, asked before any side effect so that a command decides
/// native or Python before its first write (the log line included). A file Python itself refuses (unreadable, no
/// frontmatter, not a mapping) passes: the update then fails the way Python's does.
///
/// # Errors
/// [`UpdateError::OnlyPython`] when the record holds a value this port cannot write back (a datetime).
pub fn writable(memory: &Memory) -> Result<(), UpdateError> {
    let Some(path) = memory.path.as_deref() else {
        return Ok(());
    };
    let Ok(text) = files::read_text_bounded(path, MAX_FILE_BYTES, memory.scope != "project") else {
        return Ok(());
    };
    match apply(memory, "", &[], &text) {
        Err(error @ UpdateError::OnlyPython(_)) => Err(error),
        _ => Ok(()),
    }
}

/// `update`: rewrite the memory's file with the given frontmatter keys changed or added (`None` removes a key),
/// `today` (an ISO date) being the date of the action. A new key is appended; a changed one keeps its place;
/// `valid_until_set` follows `valid_until`. Keys this module does not know and the rest of the body survive; the
/// file is replaced through a temporary one. Returns the memory read back from the file.
///
/// # Errors
/// [`UpdateError::Python`] with the exception Python raises for the read and the frontmatter,
/// [`UpdateError::Io`] when the replace fails, [`UpdateError::OnlyPython`] for a value this port cannot write.
pub fn update(memory: &Memory, today: &str, changes: &Changes) -> Result<Memory, UpdateError> {
    let path = memory
        .path
        .as_deref()
        .ok_or_else(|| UpdateError::Python(PyError::new("ValueError", "the memory has no file")))?;
    let text = files::read_text_bounded(path, MAX_FILE_BYTES, memory.scope != "project")
        .map_err(UpdateError::Python)?;
    let rewritten = apply(memory, today, changes, &text)?;
    safe_io::replace_file(path, rewritten.as_bytes(), None).map_err(UpdateError::Io)?;
    reparsed(memory)
}

#[cfg(test)]
mod tests;
