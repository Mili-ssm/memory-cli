//! The `forbidden-terms` file: its lines as terms (`parse_term`, `read_terms`).

use super::Uncertain;
use crate::py;
use std::io::ErrorKind;
use std::path::Path;

/// One term of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    /// The line number in the file, from 1.
    pub line: usize,
    pub text: String,
    pub soft: bool,
    /// A soft term that applies to one kind only.
    pub kind: Option<String>,
}

/// Why the list cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListError {
    /// The file exists but cannot be read or decoded (Python's `ForbiddenListError`): the write is refused.
    Unreadable,
    /// Python would not say the same where the file cannot even be looked up: 3.12 and 3.13 raise,
    /// while from 3.14 `Path.exists` swallows the error and Python screens against no list (fails open).
    Uncertain(Uncertain),
}

/// `_SOFT_LINE` (`^soft(?:\[([a-z]+)\])?:(.*)$`): the kind and the rest of a soft line, `None` for any other line.
fn soft_parts(line: &str) -> Option<(Option<&str>, &str)> {
    let rest = line.strip_prefix("soft")?;
    let (kind, rest) = match rest.strip_prefix('[') {
        Some(inner) => {
            let (kind, after) = inner.split_once(']')?;
            if kind.is_empty() || !kind.bytes().all(|b| b.is_ascii_lowercase()) {
                return None;
            }
            (Some(kind), after)
        }
        None => (None, rest),
    };
    let text = rest.strip_prefix(':')?;
    // `.` does not match a line feed (a line of the list never has one)
    (!text.contains('\n')).then_some((kind, text))
}

/// `parse_term`: the term of a line, `None` for a blank line or a comment.
#[must_use]
pub fn parse_term(raw: &str, line: usize) -> Option<Term> {
    let raw = py::strip(raw);
    if raw.is_empty() || raw.starts_with('#') {
        return None;
    }
    Some(match soft_parts(raw) {
        Some((kind, text)) => Term {
            line,
            text: py::strip(text).to_owned(),
            soft: true,
            kind: kind.map(str::to_owned),
        },
        None => Term {
            line,
            text: raw.to_owned(),
            soft: false,
            kind: None,
        },
    })
}

/// `read_terms`: the terms of the file at `path`, empty when there is none; read as `utf-8-sig` (one leading byte
/// order mark is dropped) and cut by `splitlines`, so a CR, a CRLF or any other Unicode line break ends a line.
///
/// # Errors
/// [`ListError::Unreadable`] when the file exists but cannot be read or decoded: the check must fail closed.
pub fn read_terms(path: &Path) -> Result<Vec<Term>, ListError> {
    match path.metadata() {
        Ok(_) => {}
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Vec::new());
        }
        Err(_) => {
            return Err(ListError::Uncertain(Uncertain(
                "the list cannot be looked up",
            )));
        }
    }
    let bytes = std::fs::read(path).map_err(|_| ListError::Unreadable)?;
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| ListError::Unreadable)?;
    Ok(py::splitlines(text)
        .into_iter()
        .enumerate()
        .filter_map(|(i, raw)| parse_term(raw, i + 1))
        .collect())
}
