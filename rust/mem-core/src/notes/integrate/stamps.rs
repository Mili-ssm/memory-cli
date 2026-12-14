//! `integrate/log.py::log_entries` with `curate.py::_integrate_stamps`: the digest of the text `mem synthesis
//! integrate` last left in each file, or an undo of it put back, read from the store's `.curation-log` as a stack.
//!
//! A log line only Python's `json` reads, a log that is not UTF-8 (Python raises) or a restore marker that names its
//! entry in a form this port does not tell apart from Python's is an `Err` with the reason: the call goes to Python.

use crate::memories::{Undone, entry_keys};
use crate::platform::file_journal::sha256_hex;
use crate::py::{self, json};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::Path;

const CURATION_LOG: &str = ".curation-log";

/// `{hub-relative path: digest}`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stamps(HashMap<String, String>);

impl Stamps {
    /// The digest recorded for the file at `rel` (with `/`). The `after` of an entry that is not text is `""`: Python
    /// compares `str()` of it, and no such text is a digest.
    #[must_use]
    pub fn digest(&self, rel: &str) -> Option<&str> {
        self.0.get(rel).map(String::as_str)
    }
}

/// `_integrate_stamps(store)`.
///
/// # Errors
/// The reason the call goes to Python.
pub fn integrate_stamps(store: &Path) -> Result<Stamps, &'static str> {
    let Ok(bytes) = std::fs::read(store.join(CURATION_LOG)) else {
        return Ok(Stamps::default()); // `_log_objects` answers `[]` for an `OSError`
    };
    let text = String::from_utf8(bytes).map_err(|_| "an integrate log that is not UTF-8")?;
    stamps_of(&py::universal_newlines(&text))
}

/// One log line that is a JSON object with a text handle, as `_log_objects` keeps it.
struct Entry {
    number: usize,
    key: String,
    map: Map<String, Value>,
}

impl Entry {
    fn text(&self, field: &str) -> Option<&str> {
        self.map.get(field).and_then(Value::as_str)
    }

    fn handle(&self) -> &str {
        self.text("handle").unwrap_or_default()
    }

    fn action(&self) -> Option<&str> {
        self.text("action")
    }
}

fn objects(text: &str) -> Result<Vec<Entry>, &'static str> {
    let lines: Vec<&str> = text.split('\n').collect();
    let keys = entry_keys(&lines);
    let mut found = Vec::new();
    for (number, line) in lines.iter().enumerate() {
        match json::parse(line) {
            Err(_) => return Err("a log line only Python's json reads"),
            Ok(Some(Value::Object(map))) if map.get("handle").is_some_and(Value::is_string) => {
                found.push(Entry {
                    number,
                    key: keys[number].clone(),
                    map,
                });
            }
            Ok(_) => {}
        }
    }
    Ok(found)
}

/// A restore marker whose `undone` is a float (`1.0` finds line 1 in Python's lookup, `isinstance` leaves it out of
/// the set of undone entries) or a list or object (Python's lookup raises `TypeError`). `Undone::add` hands over the
/// truth values and zeros of any entry.
fn names_in_a_form_python_reads_differently(marker: &Map<String, Value>) -> bool {
    match marker.get("undone") {
        Some(Value::Array(_) | Value::Object(_)) => true,
        Some(Value::Number(n)) => !(n.is_u64() || n.is_i64()),
        _ => false,
    }
}

/// `_integrate_stamps` over the text of the log, its newlines already read as text mode reads them.
fn stamps_of(text: &str) -> Result<Stamps, &'static str> {
    let entries = objects(text)?;
    let mut undone = Undone::default();
    for entry in &entries {
        undone.add(&entry.map)?;
    }
    let gone = |entry: &Entry| undone.has(entry.number, &entry.key);
    let mut newest_live: HashMap<&str, &Entry> = HashMap::new();
    let mut newest_any: HashMap<&str, &Entry> = HashMap::new();
    for entry in &entries {
        newest_any.insert(entry.handle(), entry);
        if entry.action() != Some("restore") && !gone(entry) {
            newest_live.insert(entry.handle(), entry);
        }
    }
    let mut stamps: HashMap<String, String> = newest_live
        .iter()
        .filter(|(_, entry)| entry.action() == Some("integrate"))
        .map(|(handle, entry)| {
            let after = entry.text("after").unwrap_or_default();
            ((*handle).to_owned(), after.to_owned())
        })
        .collect();
    // Python looks an undo marker up only for the newest entry of each handle
    for (handle, marker) in &newest_any {
        if marker.action() != Some("restore") {
            continue;
        }
        if names_in_a_form_python_reads_differently(&marker.map) {
            return Err(
                "an undo marker that names its entry in a form this port does not tell apart",
            );
        }
        let named = match marker.map.get("undone") {
            Some(Value::String(key)) => entries.iter().rev().find(|e| &e.key == key),
            Some(Value::Number(n)) => n
                .as_u64()
                .and_then(|line| entries.iter().find(|e| e.number as u64 == line)),
            _ => None,
        };
        let Some(named) = named.filter(|e| e.action() == Some("integrate")) else {
            continue;
        };
        if let Some(Value::String(before)) = named.map.get("before") {
            stamps.insert((*handle).to_owned(), sha256_hex(before.as_bytes()));
        }
    }
    Ok(Stamps(stamps))
}

#[cfg(test)]
mod tests;
