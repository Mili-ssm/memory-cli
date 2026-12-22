//! What the rewording's writing session reads, which proposals hold, and the word each candidate ends with.

use super::super::fill::KEPT_CHARS;
use super::super::groups::string;
use super::super::{Item, blocks, heading};
use crate::memories::{Memory, short_fault, short_problems, tallies, version_list};
use crate::py::json::value::PyValue;
use crate::py::{splitlines, squash};
use std::collections::{HashMap, HashSet};

/// The capture signals that record a failed case (`capture/extract.py`: `_FAILED`).
const FAILED_SIGNALS: [&str; 6] = [
    "owner_correction",
    "failed_then_passed",
    "verified_review_finding",
    "delegation_failed",
    "rework",
    "repeated_tool_error",
];

const SEEN_AGAIN: &str = "Seen again (";

const EARLIER: &str = "same as an earlier wording";

/// The failure signals the body records, each once: the first `Seen again (<signal>)` of each line.
fn failure_signals(body: &str) -> Vec<&str> {
    let mut seen = Vec::new();
    for line in splitlines(body) {
        let signal = line
            .split_once(SEEN_AGAIN)
            .and_then(|(_, rest)| rest.split_once(')'))
            .map(|(signal, _)| signal);
        if let Some(signal) = signal
            && FAILED_SIGNALS.contains(&signal)
            && !seen.contains(&signal)
        {
            seen.push(signal);
        }
    }
    seen
}

fn block(id: &str, m: &Memory) -> Vec<String> {
    let mut lines = heading(id, &m.claim, m.context.as_deref());
    let versions = tallies(m);
    for (i, t) in versions.iter().enumerate() {
        let mark = if i + 1 == versions.len() {
            " (present)"
        } else {
            ""
        };
        lines.push(format!(
            "version {} (worked {}, failed {}): {}{mark}",
            i + 1,
            t.worked,
            t.failed,
            squash(&t.text)
        ));
    }
    let signals = failure_signals(&m.body);
    let signals = if signals.is_empty() {
        "not recorded".to_owned()
    } else {
        signals.join(", ")
    };
    lines.push(format!("failed after it loaded: {signals}"));
    lines
}

/// One block per lesson: id, claim, context, each version with its tally, the failure signals; never an evidence quote.
#[must_use]
pub fn reword_blocks(items: &[Item<'_>]) -> String {
    blocks(items.iter().map(|(id, m)| block(id, m)))
}

/// Whether two texts differ only in case, spacing or closing punctuation.
#[must_use]
pub fn same_text(a: &str, b: &str) -> bool {
    let norm = |x: &str| {
        squash(&x.to_lowercase())
            .trim_matches([' ', '.', '!', ';', ':'])
            .to_owned()
    };
    norm(a) == norm(b)
}

/// Why a proposed short form cannot be applied, or `None`.
fn reword_problem(short: &str, m: &Memory) -> Option<String> {
    short_fault(short).or_else(|| {
        version_list(m)
            .iter()
            .any(|(_, text)| same_text(short, text))
            .then(|| EARLIER.to_owned())
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub id: String,
    pub short: String,
    pub problem: Option<String>,
}

/// The writer's answer `{"items": [{"id", "short"}]}` for the ids asked, the first item of an id deciding.
///
/// # Errors
/// When the answer is not an object with a list `items`.
pub fn validate_reword(payload: &PyValue, items: &[Item<'_>]) -> Result<Vec<Proposal>, String> {
    let Some(PyValue::List(listed)) = payload.get("items") else {
        return Err("the answer is not an object with a list `items`".to_owned());
    };
    let memories: HashMap<&str, &Memory> = items.iter().map(|(id, m)| (id.as_str(), *m)).collect();
    let mut taken = HashSet::new();
    let mut out = Vec::new();
    for item in listed {
        let Some(id) = item.get("id").and_then(string) else {
            continue;
        };
        let Some(m) = memories.get(id.as_str()) else {
            continue;
        };
        if !taken.insert(id.clone()) {
            continue;
        }
        let short = item.get("short").and_then(string).unwrap_or_default();
        out.push(Proposal {
            id,
            problem: reword_problem(&short, m),
            short: short.chars().take(KEPT_CHARS).collect(),
        });
    }
    Ok(out)
}

/// A proposal fit for the checking session: (id, memory, short form).
pub type Survivor<'a> = (String, &'a Memory, String);

/// The proposals fit for the checking session, and a refusal word for each other one:
/// `same_text` or `refused_code`. An id the writer did not answer is in neither.
#[must_use]
pub fn reword_survivors<'a>(
    proposed: &[Proposal],
    items: &[Item<'a>],
) -> (Vec<Survivor<'a>>, Vec<(String, &'static str)>) {
    let mut kept = Vec::new();
    let mut refused = Vec::new();
    for (id, m) in items {
        let Some(got) = proposed.iter().find(|p| p.id == *id) else {
            continue;
        };
        if got.problem.as_deref() == Some(EARLIER) {
            refused.push((id.clone(), "same_text"));
        } else if got.problem.is_some() || !short_problems(&m.claim, &got.short).is_empty() {
            refused.push((id.clone(), "refused_code"));
        } else {
            kept.push((id.clone(), *m, got.short.clone()));
        }
    }
    (kept, refused)
}

/// One word per candidate: `written`, `same_text`, `refused_code`, `refused_check` or `no_proposal`.
#[must_use]
pub fn reword_outcome(
    items: &[Item<'_>],
    proposed: &[Proposal],
    accepted: &[&str],
) -> Vec<(String, &'static str)> {
    let (kept, refused) = reword_survivors(proposed, items);
    items
        .iter()
        .map(|(id, _)| {
            let word = if let Some((_, word)) = refused.iter().find(|(held, _)| held == id) {
                word
            } else if !kept.iter().any(|(held, ..)| held == id) {
                "no_proposal"
            } else if accepted.contains(&id.as_str()) {
                "written"
            } else {
                "refused_check"
            };
            (id.clone(), word)
        })
        .collect()
}
