//! `common._set_field`: one frontmatter field set, added or removed with every other byte kept.
//!
//! Python writes the first line of `yaml.safe_dump(value, allow_unicode=True, default_flow_style=True,
//! width=inf)` and drops the rest, so a value that dumps to several lines loses its continuation lines. That
//! defect is neither copied nor fixed here: such a value is [`SetFieldError::MultiLine`] and the caller hands the
//! call to Python. A text with any line break inside it (U+2028 included) counts as one even where a dump may stay
//! on one line: deferring is always safe, guessing which breaks PyYAML folds is not.

use super::{Parts, join, lines_of, split};
use crate::py::is_space;
use crate::yaml::{Layout, Value, dump};

/// Why a field was not set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetFieldError {
    /// The text has no frontmatter block (Python raises `ValueError("the note has no frontmatter")`).
    NoFrontmatter,
    /// The value dumps to more than one line, or the emitter refuses it: Python's answer is not this port's.
    MultiLine,
}

fn has_line_break(text: &str) -> bool {
    text.contains(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'])
}

fn holds_line_break(value: &Value) -> bool {
    match value {
        Value::Str(text) => has_line_break(text),
        Value::List(items) => items.iter().any(holds_line_break),
        Value::Map(pairs) => pairs
            .iter()
            .any(|(key, item)| holds_line_break(key) || holds_line_break(item)),
        _ => false,
    }
}

/// The one line Python keeps of the dump of `value`.
fn rendered(value: &Value) -> Result<String, SetFieldError> {
    if holds_line_break(value) {
        return Err(SetFieldError::MultiLine);
    }
    let text = dump(value, Layout::Flow).map_err(|_| SetFieldError::MultiLine)?;
    // A bare scalar ends its document with `...`
    let text = text.strip_suffix("...\n").unwrap_or(&text);
    match text.strip_suffix('\n') {
        Some(line) if !line.contains('\n') => Ok(line.to_owned()),
        _ => Err(SetFieldError::MultiLine),
    }
}

/// The lines of the field `key`: from its own line to the last line that continues it (indented or a `- ` item).
fn field_span(lines: &[&str], key: &str) -> Option<(usize, usize)> {
    let prefix = format!("{key}:");
    let start = lines.iter().position(|line| line.starts_with(&prefix))?;
    let continues =
        |line: &str| line.starts_with("- ") || line.chars().next().is_some_and(is_space);
    let length = lines[start + 1..]
        .iter()
        .take_while(|line| continues(line))
        .count();
    Some((start, start + 1 + length))
}

/// `text` with the frontmatter field `key` set to `value` (in place when present, else last) or, for `None`,
/// removed; every other byte stays (the BOM, the line endings and the closing fence included).
///
/// # Errors
/// [`SetFieldError`]: no frontmatter, or a value Python would cut.
pub fn set_field(text: &str, key: &str, value: Option<&Value>) -> Result<String, SetFieldError> {
    let parts: Parts = split(text).ok_or(SetFieldError::NoFrontmatter)?;
    let head = parts.head();
    let mut lines = lines_of(&head);
    let line = value
        .map(|value| rendered(value).map(|line| format!("{key}: {line}")))
        .transpose()?;
    let span = field_span(&lines, key);
    let (start, end) = span.unwrap_or((lines.len(), lines.len()));
    lines.splice(start..end, line.iter().map(String::as_str));
    let head: String = lines.iter().flat_map(|line| [*line, "\n"]).collect();
    Ok(join(&head, parts.body, Some(&parts)))
}

#[cfg(test)]
mod tests;
