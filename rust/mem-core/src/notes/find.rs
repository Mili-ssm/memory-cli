//! `mem find`: the notes that match every filter and how each one prints (`notes.search._matching_notes`,
//! `commands.read.format_hit`, `short_handles`). The command layer (paging, output) lives in the binary.

use super::Note;
use super::discover::{discover_notes, note_files};
use super::resolve::handle;
use super::show::{get, in_fence, key_facts, summary_lines};
use super::topics::{Topics, TopicsError, unknown_topic_message};
use crate::py;
use crate::yaml::Value;
use std::path::Path;

const KINDS: [&str; 3] = ["literature", "knowledge", "research"];
const SNIPPET_WIDTH: usize = 200;

/// The filters of `mem find`; `None` and `false` mean no filter.
#[derive(Debug, Clone, Default)]
pub struct Filters<'a> {
    pub kind_of_note: Option<&'a str>,
    pub topic: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub status: Option<&'a str>,
    pub confidence: Option<&'a str>,
    pub level: Option<&'a str>,
    pub superseded: bool,
}

/// Why the notes could not be listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// Python prints `mem: cannot <command>: <message>` and exits 1.
    Message(String),
    /// A case this port does not reproduce: the caller runs the Python engine.
    Unsupported,
}

impl From<TopicsError> for Stop {
    fn from(error: TopicsError) -> Self {
        match error {
            TopicsError::Message(message) => Self::Message(message),
            TopicsError::Unsupported => Self::Unsupported,
        }
    }
}

/// The notes that pass the filters, in path order, and the warnings Python prints on stderr for the notes it skips.
#[derive(Debug, Default)]
pub struct Matched {
    pub notes: Vec<Note>,
    pub warnings: Vec<String>,
}

/// The note types a filter leaves: `--type`, then the types each other filter implies.
fn types<'a>(filters: &Filters<'a>) -> Vec<&'a str> {
    let mut left: Vec<&str> = filters
        .kind_of_note
        .map_or_else(|| KINDS.to_vec(), |t| vec![t]);
    let implied = [
        (filters.kind, &["literature"][..]),
        (filters.status, &["research"]),
        (filters.confidence, &["knowledge"]),
        (filters.level, &["literature", "knowledge"]),
    ];
    for (value, allowed) in implied {
        if value.is_some() {
            left.retain(|t| allowed.contains(t));
        }
    }
    left
}

fn is_text(meta: &Value, key: &str, wanted: Option<&str>) -> bool {
    wanted.is_none_or(|want| matches!(get(meta, key), Some(Value::Str(s)) if s == want))
}

fn in_scope(meta: &Value, scope: Option<&std::collections::HashSet<&str>>) -> bool {
    let Some(scope) = scope else {
        return true;
    };
    matches!(get(meta, "topics"), Some(Value::List(listed))
        if listed.iter().any(|t| matches!(t, Value::Str(s) if scope.contains(s.as_str()))))
}

/// A duplicate key is the one YAML error whose message is ours (`load_yaml`), not PyYAML's.
fn is_duplicate_key(error: &str) -> bool {
    error.starts_with("invalid YAML in frontmatter: found duplicate key ")
}

/// The parsable typed notes that match every filter. A note that cannot be read is skipped with a warning.
///
/// # Errors
/// [`Stop`]: an unknown topic or a topics file Python rejects (its message), or a case left to Python.
pub fn matching_notes(root: &Path, filters: &Filters) -> Result<Matched, Stop> {
    let types = types(filters);
    let known = Topics::load(root)?;
    let topic = filters.topic.filter(|t| !t.is_empty());
    if let Some(topic) = topic
        && !known.contains(topic)
    {
        return Err(unknown_topic_message(topic, &known).map_or(Stop::Unsupported, Stop::Message));
    }
    let scope = topic.map(|t| known.descendants(t));
    let mut matched = Matched::default();
    for note in discover_notes(root) {
        if note
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with("invalid YAML") && !is_duplicate_key(e))
        {
            return Err(Stop::Unsupported); // PyYAML's wording
        }
        if note.error.is_some() || !matches!(note.meta, Value::Map(_)) {
            let why = note
                .error
                .as_deref()
                .unwrap_or("frontmatter is not a mapping");
            matched
                .warnings
                .push(format!("mem: skipping {}: {why}", note.rel));
            continue;
        }
        let meta = &note.meta;
        let superseded = matches!(get(meta, "superseded_by"), Some(v) if *v != Value::Null);
        if types.contains(&note.kind)
            && (filters.superseded || !superseded)
            && is_text(meta, "kind", filters.kind)
            && is_text(meta, "status", filters.status)
            && is_text(meta, "confidence", filters.confidence)
            && is_text(meta, "level", filters.level)
            && in_scope(meta, scope.as_ref())
        {
            matched.notes.push(note);
        }
    }
    Ok(matched)
}

/// What each result shows besides its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    Paths,
    Titles,
    Facts,
    Snippet,
    Summary,
}

/// `str(meta.get("claim" or "title", ""))`.
pub(super) fn title(note: &Note) -> String {
    let key = if note.kind == "knowledge" {
        "claim"
    } else {
        "title"
    };
    get(&note.meta, key).map_or_else(String::new, py::str_of)
}

/// The first body line that is not blank, a heading, a table separator, inside a fenced block or the title itself,
/// with whitespace collapsed and cut at 200 characters (`snippet` without query terms).
fn snippet(note: &Note, lines: &[&str]) -> String {
    let squash = |text: &str| {
        text.split(py::is_space)
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let fenced = in_fence(lines);
    let title = squash(&title(note));
    let first = lines.iter().zip(fenced).find(|(line, inside)| {
        let stripped = py::strip(line);
        !inside
            && !stripped.is_empty()
            && squash(line) != title
            && !line.trim_start_matches(py::is_space).starts_with('#')
            && !stripped.chars().all(|c| "|-: ".contains(c))
    });
    let Some((line, _)) = first else {
        return String::new();
    };
    let text = squash(line);
    if text.chars().count() <= SNIPPET_WIDTH {
        text
    } else {
        let mut cut: String = text.chars().take(SNIPPET_WIDTH - 1).collect();
        cut.push('\u{2026}');
        cut
    }
}

/// The output lines of one note; `name` (a short handle) replaces the path.
#[must_use]
pub fn format_hit(note: &Note, detail: Detail, name: Option<&str>) -> Vec<String> {
    let shown = name.unwrap_or(&note.rel);
    if detail == Detail::Paths {
        return vec![shown.to_owned()];
    }
    let mut first = format!("{shown}\t{}", title(note));
    if detail == Detail::Titles {
        if note.kind == "knowledge" && get(&note.meta, "disputed").is_some_and(py::truthy) {
            first.push_str("  [disputed]");
        }
        return vec![first];
    }
    let mut lines = vec![first];
    if let Some(facts) = key_facts(note.kind, &note.meta) {
        lines.push(format!("  {facts}"));
    }
    let body = py::splitlines(&note.body);
    match detail {
        Detail::Summary => lines.extend(summary_lines(note.kind, &body)),
        Detail::Snippet => {
            let text = snippet(note, &body);
            if !text.is_empty() {
                lines.push(format!("  {text}"));
            }
        }
        _ => {}
    }
    lines
}

/// Path -> the shortest prefix of its handle, cut at a hyphen and at least two words long, that no other handle
/// starts with (the whole handle when none is). Every typed note counts, readable or not.
#[must_use]
pub fn short_handles(root: &Path) -> std::collections::HashMap<String, String> {
    let rels: Vec<String> = note_files(root)
        .into_iter()
        .map(|(_, _, rel)| rel)
        .collect();
    let handles: Vec<&str> = rels.iter().map(|rel| handle(rel)).collect();
    rels.iter()
        .zip(&handles)
        .map(|(rel, handle)| {
            let words: Vec<&str> = handle.split('-').collect();
            let short = (2..words.len())
                .map(|k| words[..k].join("-"))
                .find(|prefix| {
                    handles
                        .iter()
                        .filter(|h| h.starts_with(prefix.as_str()))
                        .count()
                        == 1
                })
                .unwrap_or_else(|| (*handle).to_owned());
            (rel.clone(), short)
        })
        .collect()
}

#[cfg(test)]
mod tests;
