//! The digest file of the loaded lessons and its fingerprints (`digest/lessons.py`: `read`, `topics_of`;
//! `memories/fingerprints.py`).

use super::super::Memory;
use super::choose::{INDEX, OVER, choose};
use crate::files::{code_points, escape_json};
use crate::py::{is_space, line_count, strip};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

const FILE: &str = "rules-digest.json";
const HEADING_LIMIT: usize = 80;
const SHORT_LIMIT: usize = 120;
const MIN_LESSONS: usize = 2;

/// An input Rust cannot read the way Python does; the caller defers to Python.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported(pub &'static str);

/// A handle or claim holds a stand-in for an undecodable file name byte: Python cannot encode it to hash it, so its
/// digest path fails and the block prints without the digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Unhashable;

/// One lesson's stored line and what it was written from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StoredLine {
    pub(super) text: String,
    pub(super) of: String,
    pub(super) under: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Topic {
    heading: String,
    of: String,
    lines: HashMap<String, StoredLine>,
}

/// The file's well formed topics (`{"topics": {topic: {heading, of, lines}}}`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Digest {
    topics: HashMap<String, Topic>,
}

impl Digest {
    /// Whether the file holds any topic.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.topics.is_empty()
    }

    /// `fingerprints.heading`: the stored heading when it was written for exactly these lessons and claims.
    ///
    /// # Errors
    /// [`Unhashable`] for a lesson Python cannot fingerprint.
    pub(super) fn heading(
        &self,
        topic: &str,
        lessons: &[&Memory],
    ) -> Result<Option<&str>, Unhashable> {
        let Some(entry) = self.topics.get(topic) else {
            return Ok(None);
        };
        Ok((entry.of == heading_print(lessons)?).then_some(entry.heading.as_str()))
    }

    /// `fingerprints.line`: the stored text when it matches the lesson, was written under the stored heading, and
    /// that heading is fresh.
    ///
    /// # Errors
    /// [`Unhashable`] for a lesson Python cannot fingerprint.
    pub(super) fn line(
        &self,
        topic: &str,
        m: &Memory,
        lessons: &[&Memory],
    ) -> Result<Option<&str>, Unhashable> {
        if self.heading(topic, lessons)?.is_none() {
            return Ok(None);
        }
        let entry = &self.topics[topic];
        let Some(stored) = entry.lines.get(&m.handle) else {
            return Ok(None);
        };
        let fresh = stored.of == line_print(m)? && stored.under == entry.of;
        Ok(fresh.then_some(stored.text.as_str()))
    }
}

/// `escape_json` changes only the stand-in characters.
fn encodable(text: &str) -> Result<(), Unhashable> {
    if escape_json(text) == text {
        Ok(())
    } else {
        Err(Unhashable)
    }
}

/// `_print`: the first 16 hexadecimal characters of the SHA-256 of the parts, each with white space collapsed,
/// joined by NUL.
pub(super) fn fingerprint(parts: &[&str]) -> Result<String, Unhashable> {
    let mut text = String::new();
    for (i, part) in parts.iter().enumerate() {
        encodable(part)?;
        if i > 0 {
            text.push('\0');
        }
        let words: Vec<&str> = part.split(is_space).filter(|w| !w.is_empty()).collect();
        text.push_str(&words.join(" "));
    }
    let hash = Sha256::digest(text.as_bytes());
    Ok(hash.iter().take(8).fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    }))
}

fn line_print(m: &Memory) -> Result<String, Unhashable> {
    fingerprint(&[&m.claim, m.short.as_deref().unwrap_or("")])
}

fn heading_print(lessons: &[&Memory]) -> Result<String, Unhashable> {
    let mut sorted: Vec<&&Memory> = lessons.iter().collect();
    sorted.sort_by(|a, b| code_points(&a.handle).cmp(code_points(&b.handle)));
    let parts: Vec<&str> = sorted
        .iter()
        .flat_map(|m| [m.handle.as_str(), m.claim.as_str()])
        .collect();
    fingerprint(&parts)
}

fn text_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

/// A non-empty single line with no control character, within `limit`: what a stored text must still be when read.
fn printable(text: &str, limit: usize) -> bool {
    !strip(text).is_empty()
        && line_count(text) == 1
        && !text.chars().any(|c| c < ' ' || c == '\x7f')
        && text.chars().count() <= limit
}

fn topic_of(entry: &Value) -> Option<Topic> {
    let (heading, of) = (text_of(entry, "heading")?, text_of(entry, "of")?);
    let stored = entry.get("lines")?.as_object()?;
    if !printable(heading, HEADING_LIMIT) {
        return None; // a heading that is not a plain line takes its topic's lines with it
    }
    let lines = stored
        .iter()
        .filter_map(|(handle, v)| {
            let (text, line_of, under) =
                (text_of(v, "text")?, text_of(v, "of")?, text_of(v, "under")?);
            printable(text, SHORT_LIMIT).then(|| {
                (
                    handle.clone(),
                    StoredLine {
                        text: text.to_owned(),
                        of: line_of.to_owned(),
                        under: under.to_owned(),
                    },
                )
            })
        })
        .collect();
    Some(Topic {
        heading: heading.to_owned(),
        of: of.to_owned(),
        lines,
    })
}

/// `digest.read`: the file's content in `data`; anything missing or wrong reads as empty, entry by entry.
///
/// # Errors
/// [`Unsupported`] for text Python's `json` reads and `serde_json` does not (`NaN`, `Infinity`, a lone surrogate
/// escape, a number out of range, nesting deeper than 128).
pub fn read_digest(data: Option<&Path>) -> Result<Digest, Unsupported> {
    let Some(bytes) = data.and_then(|dir| std::fs::read(dir.join(FILE)).ok()) else {
        return Ok(Digest::default());
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(Digest::default());
    };
    let raw: Value = match serde_json::from_str(&text) {
        Ok(raw) => raw,
        Err(error) => {
            let lower = text.to_ascii_lowercase();
            let wider = text.contains("NaN")
                || text.contains("Infinity")
                || lower.contains("\\ud")
                || error.to_string().contains("out of range")
                || error.to_string().contains("recursion limit");
            return if wider {
                Err(Unsupported("a digest file only Python's json reads"))
            } else {
                Ok(Digest::default())
            };
        }
    };
    let Some(topics) = raw.get("topics").and_then(Value::as_object) else {
        return Ok(Digest::default());
    };
    Ok(Digest {
        topics: topics
            .iter()
            .filter_map(|(name, entry)| Some((name.clone(), topic_of(entry)?)))
            .collect(),
    })
}

/// `topics_of`: the ready global lessons (loaded, or left as over the limit or index only) by topic, topics with
/// two or more.
#[must_use]
pub fn topics_of<'a>(global: &'a [Memory], today: &str) -> HashMap<String, Vec<&'a Memory>> {
    let choice = choose(&[], global, today);
    let mut groups: HashMap<String, Vec<&Memory>> = HashMap::new();
    let left = choice
        .left
        .iter()
        .filter(|(_, why)| *why == OVER || *why == INDEX)
        .map(|(m, _)| *m);
    for m in choice.loaded.iter().copied().chain(left) {
        if let Some(topic) = m.topic.as_deref().filter(|t| !t.is_empty()) {
            groups.entry(topic.to_owned()).or_default().push(m);
        }
    }
    groups.retain(|_, lessons| lessons.len() >= MIN_LESSONS);
    groups
}
