//! What one run of the digest step asks for (`pruned`, `work`, `blocks`).

use super::{Digest, DigestState, Topics, Unhashable, heading_print, line_print};
use crate::files::code_points;
use crate::memories::{Memory, valid_short};
use crate::py::json::Mode;
use crate::py::json::value::PyValue;
use crate::py::squash;
use sha2::{Digest as _, Sha256};
use std::collections::{HashMap, HashSet};

/// Tries of one heading or one line before it is left alone.
const DIGEST_ATTEMPTS: i128 = 2;
/// Lessons one run asks lines for; a topic is never split.
const DIGEST_LIMIT: usize = 30;

/// What a run does with a topic's heading (a given up one asks for nothing, so it is in no [`Work`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heading {
    /// The stored heading is fresh.
    Keep(String),
    Write,
}

/// What one topic asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct Work<'a> {
    pub topic: String,
    /// Every ready lesson of the topic.
    pub lessons: Vec<&'a Memory>,
    pub heading: Heading,
    /// The lessons that need a line.
    pub write: Vec<&'a Memory>,
    /// Handle and stored text of the lessons whose line is still written from their claim and short form.
    pub keep: HashMap<String, String>,
}

impl Work<'_> {
    /// Whether the run asks a line for the lesson.
    pub(super) fn writes(&self, handle: &str) -> bool {
        self.write.iter().any(|m| m.handle == handle)
    }
}

/// `_heading_key`.
///
/// # Errors
/// [`Unhashable`] for a lesson Python cannot fingerprint.
pub fn heading_key(topic: &str, lessons: &[&Memory]) -> Result<String, Unhashable> {
    Ok(format!("h:{topic}@{}", heading_print(lessons)?))
}

/// `_line_key`.
///
/// # Errors
/// [`Unhashable`] for a lesson Python cannot fingerprint.
pub fn line_key(m: &Memory, lessons: &[&Memory]) -> Result<String, Unhashable> {
    Ok(format!(
        "l:{}@{}@{}",
        m.handle,
        line_print(m)?,
        heading_print(lessons)?
    ))
}

fn has_short(m: &Memory) -> bool {
    m.short.as_deref().is_some_and(valid_short)
}

/// The hash of the keys of every text asked for: what the count of failed sessions belongs to.
///
/// # Errors
/// [`Unhashable`] for a lesson Python cannot fingerprint.
pub fn asked_print(works: &[Work<'_>]) -> Result<String, Unhashable> {
    let mut keys = Vec::new();
    for w in works {
        if w.heading == Heading::Write {
            keys.push(heading_key(&w.topic, &w.lessons)?);
        }
        for m in &w.write {
            keys.push(line_key(m, &w.lessons)?);
        }
    }
    keys.sort_by(|a, b| code_points(a).cmp(code_points(b)));
    let list = PyValue::List(keys.into_iter().map(PyValue::Str).collect());
    let text = list.dumps(Mode::AsciiSurrogateEscape);
    Ok(format!("{:x}", Sha256::digest(text.as_bytes())))
}

/// `pruned`: the digest and the state without what no longer applies: topics that are not in `topics`, lines of
/// lessons that left their topic, and tries of texts that can no longer be asked for.
///
/// # Errors
/// [`Unhashable`] for a lesson Python cannot fingerprint.
pub fn pruned(
    digest: &Digest,
    state: &DigestState,
    topics: &Topics<'_>,
) -> Result<(Digest, DigestState), Unhashable> {
    let mut keys = HashSet::new();
    for (topic, lessons) in topics {
        keys.insert(heading_key(topic, lessons)?);
        for m in lessons.iter().filter(|m| has_short(m)) {
            keys.insert(line_key(m, lessons)?);
        }
    }
    let mut new = digest.clone();
    new.topics.retain(|topic, entry| {
        let Some(lessons) = topics.get(topic) else {
            return false;
        };
        entry
            .lines
            .retain(|handle, _| lessons.iter().any(|m| m.handle == *handle));
        true
    });
    let mut state = state.clone();
    state.tries.retain(|(key, _)| keys.contains(key));
    Ok((new, state))
}

/// What one topic asks for, or `None` when its heading is given up or nothing is left to write.
fn topic_work<'a>(
    topic: &str,
    lessons: &[&'a Memory],
    digest: &Digest,
    state: &DigestState,
) -> Result<Option<Work<'a>>, Unhashable> {
    let heading = match digest.heading(topic, lessons)? {
        Some(kept) => Heading::Keep(kept.to_owned()),
        None if state.tries_of(&heading_key(topic, lessons)?) >= DIGEST_ATTEMPTS => {
            return Ok(None);
        }
        None => Heading::Write,
    };
    let stored = digest.topics.get(topic).map(|t| &t.lines);
    let mut write = Vec::new();
    let mut keep = HashMap::new();
    for &m in lessons.iter().filter(|m| has_short(m)) {
        match stored.and_then(|lines| lines.get(&m.handle)) {
            Some(old) if old.of == line_print(m)? => {
                keep.insert(m.handle.clone(), old.text.clone());
            }
            _ if state.tries_of(&line_key(m, lessons)?) < DIGEST_ATTEMPTS => write.push(m),
            _ => {}
        }
    }
    let idle = write.is_empty() && matches!(heading, Heading::Keep(_));
    Ok((!idle).then(|| Work {
        topic: topic.to_owned(),
        lessons: lessons.to_vec(),
        heading,
        write,
        keep,
    }))
}

/// `work`: what one run asks for, by topic in the order of the names. Lessons without a valid short form get no
/// line.
///
/// # Errors
/// [`Unhashable`] for a lesson Python cannot fingerprint.
pub fn work<'a>(
    topics: &Topics<'a>,
    digest: &Digest,
    state: &DigestState,
) -> Result<Vec<Work<'a>>, Unhashable> {
    let mut names: Vec<&String> = topics.keys().collect();
    names.sort_by(|a, b| code_points(a).cmp(code_points(b)));
    let mut out = Vec::new();
    let mut asked = 0;
    for topic in names {
        if asked >= DIGEST_LIMIT {
            break;
        }
        if let Some(found) = topic_work(topic, &topics[topic], digest, state)? {
            asked += found.write.len();
            out.push(found);
        }
    }
    Ok(out)
}

fn lesson_block(m: &Memory, w: &Work<'_>) -> String {
    let writes = w.writes(&m.handle);
    let mut rows = vec![
        format!("id: g:{}", m.handle),
        format!("do: {}", if writes { "write" } else { "keep" }),
        format!("claim: {}", squash(&m.claim)),
    ];
    if let Some(context) = m.context.as_deref().filter(|c| !c.is_empty()) {
        rows.push(format!("context: {}", squash(context)));
    }
    rows.push(format!(
        "short: {}",
        squash(m.short.as_deref().unwrap_or("None"))
    ));
    if let Some(line) = w.keep.get(&m.handle) {
        rows.push(format!("line: {}", squash(line)));
    }
    rows.join("\n")
}

/// `blocks`: what the writer reads. A lesson prints only when it is written or kept; the header of a topic is a
/// block of its own.
#[must_use]
pub fn blocks(works: &[Work<'_>]) -> String {
    let topic_block = |w: &Work<'_>| {
        let heading = match &w.heading {
            Heading::Keep(text) => format!("heading (keep): {}", squash(text)),
            Heading::Write => "heading: write".to_owned(),
        };
        let mut items = vec![format!("topic: {}\n{heading}", squash(&w.topic))];
        items.extend(
            w.lessons
                .iter()
                .filter(|m| w.writes(&m.handle) || w.keep.contains_key(&m.handle))
                .map(|m| lesson_block(m, w)),
        );
        items.join("\n\n")
    };
    works
        .iter()
        .map(topic_block)
        .collect::<Vec<_>>()
        .join("\n\n\n")
}
