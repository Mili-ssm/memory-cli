//! What the fill's writing and checking sessions read, and what of their answers holds.

use super::super::groups::string;
use super::super::{Item, blocks, heading};
use crate::memories::{short_fault, valid_topic};
use crate::py::json::value::PyValue;
use crate::py::squash;
use std::collections::{HashMap, HashSet};

/// The model's text of a short form kept for the owner to repair is cut to this many characters.
pub(in super::super) const KEPT_CHARS: usize = 300;

/// One block per lesson: id, claim, context.
#[must_use]
pub fn fill_lines(candidates: &[Item<'_>]) -> String {
    blocks(
        candidates
            .iter()
            .map(|(id, m)| heading(id, &m.claim, m.context.as_deref())),
    )
}

/// Why a proposed short form or topic cannot be applied, or `None` when both can.
#[must_use]
pub fn fill_problem(short: &str, topic: &str) -> Option<String> {
    let mut found: Vec<String> = short_fault(short).into_iter().collect();
    if !valid_topic(topic) {
        found.push("topic must be one or two lowercase words".to_owned());
    }
    (!found.is_empty()).then(|| found.join("; "))
}

#[derive(Debug, Clone, Copy)]
pub struct CheckItem<'a> {
    pub id: &'a str,
    pub claim: &'a str,
    pub context: Option<&'a str>,
    pub short: &'a str,
}

/// What the checking model reads: id, claim, context and short form of each lesson.
#[must_use]
pub fn check_lines(items: &[CheckItem<'_>]) -> String {
    blocks(items.iter().map(|item| {
        let mut lines = heading(item.id, item.claim, item.context);
        lines.push(format!("short: {}", squash(item.short)));
        lines
    }))
}

/// `{"verdicts": [{"id", "reason", "faithful"}]}` as id to faithful, where only an exact `true` counts. `None` for an
/// unusable answer: no list, or not exactly one verdict for every id asked (another id is ignored).
#[must_use]
pub fn validate_check(payload: &PyValue, ids: &[&str]) -> Option<HashMap<String, bool>> {
    let Some(PyValue::List(verdicts)) = payload.get("verdicts") else {
        return None;
    };
    let known: HashSet<&str> = ids.iter().copied().collect();
    let mut seen = HashMap::new();
    for verdict in verdicts {
        let Some(id) = verdict.get("id").and_then(string) else {
            continue;
        };
        if !known.contains(id.as_str()) {
            continue;
        }
        let faithful = verdict.get("faithful") == Some(&PyValue::Bool(true));
        if seen.insert(id, faithful).is_some() {
            return None;
        }
    }
    (seen.len() == known.len()).then_some(seen)
}

/// One item of the writer's answer; `problem` is set when the short form or the topic is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filled {
    pub id: String,
    pub short: String,
    pub topic: String,
    pub problem: Option<String>,
}

fn filled(id: String, item: &PyValue) -> Filled {
    // a short form Python holds with a lone surrogate is never stored with a replacement character
    let lone = matches!(item.get("short"), Some(PyValue::LoneStr(_)));
    let short = item
        .get("short")
        .filter(|_| !lone)
        .and_then(string)
        .unwrap_or_default();
    let topic = item.get("topic").and_then(string).unwrap_or_default();
    let problem = if lone {
        Some("short holds a lone surrogate".to_owned())
    } else {
        fill_problem(&short, &topic)
    };
    Filled {
        id,
        short: short.chars().take(KEPT_CHARS).collect(),
        topic,
        problem,
    }
}

/// `{"items": [{"id", "short", "topic"}]}` as the items of the ids asked, the first of an id deciding, and a reason
/// for each dropped one.
#[must_use]
pub fn validate_fill(payload: &PyValue, ids: &[&str]) -> (Vec<Filled>, Vec<String>) {
    let Some(PyValue::List(items)) = payload.get("items") else {
        let why = "the answer is not an object with a list `items`";
        return (Vec::new(), vec![why.to_owned()]);
    };
    let known: HashSet<&str> = ids.iter().copied().collect();
    let mut taken = HashSet::new();
    let mut kept = Vec::new();
    let mut reasons = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let n = i + 1;
        match item.get("id").and_then(string) {
            None => reasons.push(format!("item {n}: not an object with an id")),
            Some(id) if !known.contains(id.as_str()) => {
                reasons.push(format!("item {n}: unknown id {id}"));
            }
            Some(id) if !taken.insert(id.clone()) => {
                reasons.push(format!("item {n}: repeats {id}"));
            }
            Some(id) => kept.push(filled(id, item)),
        }
    }
    (kept, reasons)
}
