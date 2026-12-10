//! The curation log (`memories/journal.py::log_before`): each record file's text before an action changes it.

use super::super::model::Memory;
use crate::files::{decode_utf8, io_error};
use crate::platform::safe_io;
use crate::py::PyError;
use std::fmt::Write as _;
use std::path::Path;

pub(in crate::memories) const CURATION_LOG: &str = ".curation-log";

/// `json.dumps` of a string with `ensure_ascii=False`: quotes, backslashes and C0 controls are escaped, nothing
/// else.
fn json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `json.dumps` of an object whose values are all strings: `{"k": "v", ...}` and a newline.
fn object(pairs: &[(&str, &str)]) -> String {
    let mut out = String::from("{");
    for (i, (key, value)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        json_string(&mut out, key);
        out.push_str(": ");
        json_string(&mut out, value);
    }
    out.push_str("}\n");
    out
}

/// The line `log_before` appends: `{"t": ..., "action": ..., "handle": ..., "before": ...}` and a newline.
fn line(now: &str, action: &str, handle: &str, before: &str) -> String {
    object(&[
        ("t", now),
        ("action", action),
        ("handle", handle),
        ("before", before),
    ])
}

/// The line `common._group_entries` writes for one file of a logged group: the file's text before the action and the
/// digest of its text after it, under one `group` id.
#[must_use]
pub fn group_line(
    now: &str,
    action: &str,
    (handle, group): (&str, &str),
    (before, after): (&str, &str),
) -> String {
    group_object(now, action, (handle, group), (before, after), None)
}

/// `group_line` for a file that was renamed: the hub-relative path it had before (`from`) ends the line.
#[must_use]
pub fn moved_group_line(
    now: &str,
    action: &str,
    (handle, group): (&str, &str),
    (before, after): (&str, &str),
    from: &str,
) -> String {
    group_object(now, action, (handle, group), (before, after), Some(from))
}

fn group_object(
    now: &str,
    action: &str,
    (handle, group): (&str, &str),
    (before, after): (&str, &str),
    from: Option<&str>,
) -> String {
    let mut pairs = vec![
        ("t", now),
        ("action", action),
        ("handle", handle),
        ("group", group),
        ("before", before),
        ("after", after),
    ];
    pairs.extend(from.map(|from| ("from", from)));
    object(&pairs)
}

/// The line `undo_marker_line` gives: the restore that used the log entry with this `key`.
fn marker(now: &str, handle: &str, key: &str) -> String {
    object(&[
        ("t", now),
        ("action", "restore"),
        ("handle", handle),
        ("undone", key),
    ])
}

/// `log_before` for the file at `path` (a record that is not a memory, such as a synthesis): append `before`, the
/// file's whole current text, to the `.curation-log` beside it, under `handle`. `now` is the stamp `usage::utc_stamp`
/// gives.
///
/// # Errors
/// The error of appending to the log, which the caller words with `files::io_error` on the log's path.
pub fn log_text_before(
    path: &Path,
    (handle, action): (&str, &str),
    before: &str,
    now: &str,
) -> std::io::Result<()> {
    let log = path.parent().unwrap_or(Path::new("")).join(CURATION_LOG);
    safe_io::append_text(&log, &line(now, action, handle, before))
}

/// `log_before`: append the file's whole current text to the `.curation-log` beside it, before an action changes
/// the file. `now` is the stamp `usage::utc_stamp` gives.
///
/// # Errors
/// The exception Python raises when the file cannot be read or decoded, or the log cannot be appended.
pub fn log_before(memory: &Memory, action: &str, now: &str) -> Result<(), PyError> {
    let path = memory
        .path
        .as_deref()
        .ok_or_else(|| PyError::new("ValueError", "the memory has no file"))?;
    let bytes = std::fs::read(path).map_err(|e| io_error(path, &e))?;
    let before = decode_utf8(bytes)?;
    let log = path.parent().unwrap_or(Path::new("")).join(CURATION_LOG);
    log_text_before(path, (&memory.handle, action), &before, now).map_err(|e| io_error(&log, &e))
}

/// `journal.restore`: put back the text a log entry holds, byte for byte, through a temporary file, then log that
/// the entry with `key` was used. `now` is the stamp `usage::utc_stamp` gives.
///
/// # Errors
/// The exception Python raises when the file cannot be replaced or the log cannot be appended.
pub(in crate::memories) fn restore(
    path: &Path,
    handle: &str,
    (before, key): (&str, &str),
    now: &str,
) -> Result<(), PyError> {
    safe_io::replace_file(path, before.as_bytes(), None).map_err(|e| io_error(path, &e))?;
    let log = path.parent().unwrap_or(Path::new("")).join(CURATION_LOG);
    safe_io::append_text(&log, &marker(now, handle, key)).map_err(|e| io_error(&log, &e))
}

#[cfg(test)]
mod tests {
    use super::{line, marker};

    #[test]
    fn the_line_is_json_dumps_without_ascii_escapes() {
        assert_eq!(
            line(
                "2026-12-06T08:00:00Z",
                "confirm",
                "a-b",
                "x\n\"é\"\u{1}\u{7f}😀\\\r\t"
            ),
            "{\"t\": \"2026-12-06T08:00:00Z\", \"action\": \"confirm\", \"handle\": \"a-b\", \"before\": \"x\\n\\\"é\\\"\\u0001\u{7f}😀\\\\\\r\\t\"}\n"
        );
    }

    #[test]
    fn the_undo_marker_is_json_dumps_of_its_four_keys() {
        assert_eq!(
            marker("2026-12-06T08:00:00Z", "a-é", "0123456789abcdef#1"),
            "{\"t\": \"2026-12-06T08:00:00Z\", \"action\": \"restore\", \"handle\": \"a-é\", \"undone\": \"0123456789abcdef#1\"}\n"
        );
    }
}
