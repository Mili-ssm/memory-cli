//! The model answers: what is kept of the writer's (`validate`) and the checker's (`_digest_verdicts` of
//! `corroborate/digest.py`), the form rules of a heading and a line, and what the checker judges (`pairs`).

use super::{HEADING_LIMIT, Heading, SHORT_LIMIT, Work};
use crate::memories::{Memory, short_problems};
use crate::py::json::value::PyValue;
use crate::py::{line_count, squash, strip};
use std::collections::HashMap;

/// The writer's answer is not the shape [`validate`] expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DigestFormatError;

impl std::fmt::Display for DigestFormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the answer must be an object with a list `topics`")
    }
}

impl std::error::Error for DigestFormatError {}

/// The writer's answer by topic.
pub type Proposals = HashMap<String, Proposal>;

/// The checker's answer by id.
pub type Verdicts = HashMap<String, Verdict>;

/// What the writer gave for one topic.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Proposal {
    pub heading: Option<String>,
    /// Handle and line, for lessons that were asked.
    pub lines: HashMap<String, String>,
}

/// The checker's judgment of one pair; only the value `true` counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verdict {
    pub fits: bool,
    pub faithful: bool,
    pub reason: Option<String>,
}

/// One line the checker judges.
#[derive(Debug, Clone, PartialEq)]
pub struct DigestPair<'a> {
    /// `g:<handle>`.
    pub id: String,
    pub lesson: &'a Memory,
    pub heading: String,
    pub line: String,
}

fn get<'a>(value: &'a PyValue, key: &str) -> Option<&'a PyValue> {
    match value {
        PyValue::Dict(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
        _ => None,
    }
}

fn list<'a>(value: &'a PyValue, key: &str) -> Option<&'a [PyValue]> {
    match get(value, key)? {
        PyValue::List(items) => Some(items),
        _ => None,
    }
}

fn text<'a>(value: &'a PyValue, key: &str) -> Option<&'a str> {
    get(value, key)?.as_text()
}

/// A text to be stored. One with a lone surrogate, which no file can hold, reads as a control character, so the
/// form rules refuse it.
fn answered_text(value: &PyValue, key: &str) -> Option<String> {
    match get(value, key)? {
        PyValue::Str(text) => Some(text.clone()),
        PyValue::LoneStr(_) => Some("\0".to_owned()),
        _ => None,
    }
}

/// The lines the answer gives to lessons that were asked, the first of each.
fn answered_lines(item: &PyValue, w: &Work<'_>) -> HashMap<String, String> {
    let mut lines = HashMap::new();
    for entry in list(item, "lines").unwrap_or_default() {
        let handle = text(entry, "id")
            .and_then(|id| id.strip_prefix("g:"))
            .filter(|handle| w.writes(handle));
        if let (Some(handle), Some(line)) = (handle, answered_text(entry, "line")) {
            lines.entry(handle.to_owned()).or_insert(line);
        }
    }
    lines
}

/// `validate`: the writer's answer by topic; only what was asked is kept, the first answer of each topic.
///
/// # Errors
/// [`DigestFormatError`] unless the answer is an object with a list `topics`.
pub fn validate(payload: &PyValue, works: &[Work<'_>]) -> Result<Proposals, DigestFormatError> {
    let items = list(payload, "topics").ok_or(DigestFormatError)?;
    let mut out = HashMap::new();
    for item in items {
        let Some(w) = text(item, "topic").and_then(|name| works.iter().find(|w| w.topic == name))
        else {
            continue;
        };
        out.entry(w.topic.clone()).or_insert_with(|| Proposal {
            heading: answered_text(item, "heading").filter(|_| w.heading == Heading::Write),
            lines: answered_lines(item, w),
        });
    }
    Ok(out)
}

/// The checker's answer by id, the first of each id; `None` when it is not an answer. An id it left out is neither
/// passed nor refused.
#[must_use]
pub fn verdicts_of(payload: &PyValue) -> Option<Verdicts> {
    let mut out = HashMap::new();
    for v in list(payload, "verdicts")? {
        let Some(id) = text(v, "id") else {
            continue;
        };
        out.entry(id.to_owned()).or_insert_with(|| Verdict {
            fits: get(v, "fits") == Some(&PyValue::Bool(true)),
            faithful: get(v, "faithful") == Some(&PyValue::Bool(true)),
            reason: text(v, "reason").map(str::to_owned),
        });
    }
    Some(out)
}

fn form_problem(text: &str, limit: usize) -> Option<String> {
    let problem = if strip(text).is_empty() {
        "empty"
    } else if line_count(text) != 1 {
        "more than one line"
    } else if text.chars().any(|c| c < ' ' || c == '\x7f') {
        "a control character"
    } else if text != strip(text) {
        "spaces at its ends"
    } else if text.chars().count() > limit {
        return Some(format!("over {limit} characters"));
    } else {
        return None;
    };
    Some(problem.to_owned())
}

/// `heading_problem`: what keeps `text` from being a heading.
#[must_use]
pub fn heading_problem(text: &str) -> Option<String> {
    form_problem(text, HEADING_LIMIT).or_else(|| {
        text.ends_with(['.', ':'])
            .then(|| "ends with a period or a colon".to_owned())
    })
}

/// `line_problem`: what keeps `text` from being the line of the lesson.
#[must_use]
pub fn line_problem(text: &str, m: &Memory) -> Option<String> {
    form_problem(text, SHORT_LIMIT).or_else(|| {
        let problems = short_problems(&m.claim, text);
        (!problems.is_empty()).then(|| problems.join("; "))
    })
}

/// The pairs of one topic: none unless its heading is kept or passes the form rules.
pub(super) fn topic_pairs<'a>(w: &Work<'a>, proposed: Option<&Proposal>) -> Vec<DigestPair<'a>> {
    let head = match &w.heading {
        Heading::Write => proposed
            .and_then(|p| p.heading.as_deref())
            .filter(|h| heading_problem(h).is_none()),
        Heading::Keep(kept) => Some(kept.as_str()),
    };
    let Some(head) = head else {
        return Vec::new();
    };
    let line_of = |m: &Memory| {
        let written = proposed
            .and_then(|p| p.lines.get(&m.handle))
            .filter(|_| w.writes(&m.handle))
            .filter(|line| line_problem(line, m).is_none());
        // a rewritten heading has its kept lines judged under it too
        written.or_else(|| {
            w.keep
                .get(&m.handle)
                .filter(|_| w.heading == Heading::Write)
        })
    };
    w.lessons
        .iter()
        .filter_map(|&m| {
            Some(DigestPair {
                id: format!("g:{}", m.handle),
                lesson: m,
                heading: head.to_owned(),
                line: line_of(m)?.clone(),
            })
        })
        .collect()
}

/// `_digest_pair_text`: what the checker reads, a block per pair.
#[must_use]
pub fn pair_text(pairs: &[DigestPair<'_>]) -> String {
    let block = |p: &DigestPair<'_>| {
        let mut rows = vec![
            format!("id: {}", p.id),
            format!("claim: {}", squash(&p.lesson.claim)),
        ];
        if let Some(context) = p.lesson.context.as_deref().filter(|c| !c.is_empty()) {
            rows.push(format!("context: {}", squash(context)));
        }
        rows.push(format!("heading: {}", squash(&p.heading)));
        rows.push(format!("line: {}", squash(&p.line)));
        rows.join("\n")
    };
    pairs.iter().map(block).collect::<Vec<_>>().join("\n\n")
}

/// `pairs`: every line the checker judges.
#[must_use]
pub fn pairs<'a>(works: &[Work<'a>], proposed: &Proposals) -> Vec<DigestPair<'a>> {
    works
        .iter()
        .flat_map(|w| topic_pairs(w, proposed.get(&w.topic)))
        .collect()
}
