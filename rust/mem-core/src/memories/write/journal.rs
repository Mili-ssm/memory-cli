//! The curation log (`memories/journal.py::log_before`): each record file's text before an action changes it.

use super::super::model::Memory;
use crate::files::{decode_utf8, io_error};
use crate::platform::safe_io;
use crate::py::PyError;
use std::fmt::Write as _;
use std::path::Path;

const CURATION_LOG: &str = ".curation-log";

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

/// The line `log_before` appends: `{"t": ..., "action": ..., "handle": ..., "before": ...}` and a newline.
fn line(now: &str, action: &str, handle: &str, before: &str) -> String {
    let mut out = String::from("{");
    for (i, (key, value)) in [
        ("t", now),
        ("action", action),
        ("handle", handle),
        ("before", before),
    ]
    .into_iter()
    .enumerate()
    {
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
    safe_io::append_text(&log, &line(now, action, &memory.handle, &before))
        .map_err(|e| io_error(&log, &e))
}

#[cfg(test)]
mod tests {
    use super::line;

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
}
