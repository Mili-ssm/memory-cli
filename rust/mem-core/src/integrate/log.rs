//! The curation log read as a stack (`log.py`): every entry with a handle, oldest first, with whether a restore marker
//! has cancelled it.

use crate::memories::{Undone, entry_keys};
use crate::py::json::{has_lone_surrogate, parse_wide};
use serde_json::Value;
use std::path::Path;

pub use crate::platform::store_write::CURATION_LOG;

/// One log entry that is a JSON object with a text `handle`, with the fields the undo reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// The line number, from 0, as `mem restore` numbers them.
    pub line: usize,
    pub key: String,
    pub handle: String,
    /// The `group` when it is text; any other value never equals a group id.
    pub group: Option<String>,
    /// The `before` field is text (an entry that holds a file's text).
    pub has_before: bool,
    /// The `after` digest when it is text.
    pub after: Option<String>,
    /// A restore marker has cancelled this entry.
    pub cancelled: bool,
}

fn text_of(map: &serde_json::Map<String, Value>, field: &str) -> Option<String> {
    match map.get(field) {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

/// `log_entries` over the log's text, split on a line feed only after `read_text`'s newline translation (a CRLF and a
/// lone CR are line ends).
///
/// # Errors
/// The reason when a line is one only Python's `json` reads, holds a lone surrogate, or a restore marker names its
/// entry in a form this port does not tell apart: the caller must not guess.
pub fn entries_of(text: &str) -> Result<Vec<LogEntry>, &'static str> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let keys = entry_keys(&lines);
    let mut objects = Vec::new();
    for (number, line) in lines.iter().enumerate() {
        match parse_wide(line) {
            Err(_) => return Err("a curation log line only Python's json reads"),
            Ok(Some(Value::Object(map))) if matches!(map.get("handle"), Some(Value::String(_))) => {
                if has_lone_surrogate(line) {
                    return Err("a curation log entry holding a lone surrogate escape");
                }
                objects.push((number, map));
            }
            Ok(_) => {}
        }
    }
    let mut undone = Undone::default();
    for (_, map) in &objects {
        undone.add(map)?;
    }
    Ok(objects
        .into_iter()
        .map(|(number, map)| LogEntry {
            line: number,
            key: keys[number].clone(),
            handle: text_of(&map, "handle").unwrap_or_default(),
            group: text_of(&map, "group"),
            has_before: matches!(map.get("before"), Some(Value::String(_))),
            after: text_of(&map, "after"),
            cancelled: undone.has(number, &keys[number]),
        })
        .collect())
}

/// `log_entries(store)`: a log that cannot be read is no entry (`OSError` is swallowed, as Python does); a text that is
/// no UTF-8 is an error (Python's `UnicodeDecodeError`), never an empty log.
///
/// # Errors
/// As [`entries_of`], and when the log is no UTF-8.
pub fn log_entries(store: &Path) -> Result<Vec<LogEntry>, &'static str> {
    match std::fs::read(store.join(CURATION_LOG)) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => entries_of(&text),
            Err(_) => Err("the curation log is not UTF-8 text"),
        },
        Err(_) => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::{entries_of, log_entries};

    #[test]
    fn a_marker_cancels_the_entry_it_names_by_key_or_by_line() {
        let first = r#"{"handle": "a", "group": "g", "before": "x", "after": "h"}"#;
        let again = entries_of(&format!("{first}\n")).unwrap();
        let key = again[0].key.clone();
        let marker = format!(r#"{{"action": "restore", "handle": "a", "undone": "{key}"}}"#);
        let got = entries_of(&format!("{first}\nnot json\n\n{marker}\n[1]")).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got[0].cancelled && !got[1].cancelled);
        assert_eq!(got[0].group.as_deref(), Some("g"));
        let by_line = r#"{"action": "restore", "handle": "a", "undone": 0}"#;
        assert!(entries_of(&format!("{first}\n{by_line}")).unwrap()[0].cancelled);
    }

    #[test]
    fn an_entry_without_a_text_handle_is_no_entry_and_an_odd_marker_refuses() {
        assert_eq!(entries_of(r#"{"handle": 3}"#).unwrap().len(), 0);
        let odd = r#"{"action": "restore", "handle": "a", "undone": true}"#;
        assert!(entries_of(odd).is_err());
    }

    #[test]
    fn crlf_and_a_lone_cr_end_a_line_as_python_read_text_does() {
        let a = r#"{"handle": "a", "group": "g"}"#;
        let b = r#"{"handle": "b", "group": "g"}"#;
        let got = entries_of(&format!("{a}\r\n{b}\rnot json")).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].line, got[1].line), (0, 1));
        assert_eq!(got[1].handle, "b");
    }

    #[test]
    fn a_log_that_is_no_utf8_is_an_error_not_an_empty_log() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(log_entries(dir.path()), Ok(Vec::new()));
        std::fs::write(dir.path().join(super::CURATION_LOG), b"\xff{}\n").unwrap();
        assert!(log_entries(dir.path()).is_err());
    }
}
