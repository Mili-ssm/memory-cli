//! Reading a note's parsed frontmatter and body the way several note commands do: a field of the metadata, the title,
//! the lines inside fenced code.

use super::Note;
use crate::py;
use crate::yaml::Value;
use crate::yaml::python;

/// The value of a text key of a mapping; `None` for any other value.
pub(super) fn get<'a>(meta: &'a Value, key: &str) -> Option<&'a Value> {
    match meta {
        Value::Map(pairs) => pairs
            .iter()
            .find(|(k, _)| matches!(k, Value::Str(s) if s == key))
            .map(|(_, v)| v),
        _ => None,
    }
}

/// `str(meta.get("claim" or "title", ""))`.
pub(super) fn title(note: &Note) -> String {
    let key = if note.kind == "knowledge" {
        "claim"
    } else {
        "title"
    };
    get(&note.meta, key).map_or_else(String::new, python::str_of)
}

/// Per line: whether it is a fence line or inside a fenced code block (`links._in_fence`).
pub(super) fn in_fence(lines: &[&str]) -> Vec<bool> {
    /// The run of backticks or tildes of an opening fence (up to three leading spaces), else `None`.
    fn fence(line: &str) -> Option<&str> {
        let rest = line.trim_start_matches(' ');
        if line.len() - rest.len() > 3 {
            return None;
        }
        let first = rest.chars().next().filter(|c| *c == '`' || *c == '~')?;
        let run = rest.len() - rest.trim_start_matches(first).len();
        (run >= 3).then(|| &rest[..run])
    }
    let mut flags = Vec::with_capacity(lines.len());
    let mut open: Option<&str> = None;
    for line in lines {
        let found = fence(line);
        match open {
            None => {
                open = found;
                flags.push(open.is_some());
            }
            Some(current) => {
                if let Some(run) = found
                    && run.starts_with(&current[..1])
                    && run.len() >= current.len()
                    && py::strip(line) == run
                {
                    open = None;
                }
                flags.push(true);
            }
        }
    }
    flags
}
