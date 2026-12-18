//! Which of the candidates a model proposes are kept, and why the others are dropped (`validate` and its reasons
//! in `capture/extract.py`). The model's answer is untrusted: an odd candidate is dropped with a reason, never a
//! panic.

use super::parts::bodies;
use super::value::text;
use crate::memories::{REACHES, STRONG, WEIGHTS, containment, terms, token_set};
use crate::py::json::value::PyValue;
use crate::py::squash;
use std::collections::{HashMap, HashSet};

pub const MAX_CANDIDATES: usize = 5;
pub const CLAIM_MIN: usize = 20;
pub const CLAIM_MAX: usize = 400;
pub const EVIDENCE_MIN: usize = 15;
pub const CONTEXT_LIMIT: usize = 300;
/// A parent claim this long, found inside a new claim, makes that claim an echo.
const ECHO_LONG_PARENT_TERMS: usize = 10;
/// The larger share of one claim's terms found in the other, in either direction.
const SAME_AS_MIN: f64 = 0.3;
pub const KINDS: [&str; 3] = ["lesson", "pitfall", "decision"];
pub const FORMS: [&str; 2] = ["suggestion", "recommendation"];
pub const SIGNALS: [&str; 11] = [
    "owner_correction",
    "failed_then_passed",
    "verified_review_finding",
    "plan_changed_by_review",
    "delegation_failed",
    "rework",
    "repeated_tool_error",
    "decision_with_reason",
    "owner_approval",
    "owner_request_paid_off",
    "effective_practice",
];
const OWNER_SIGNALS: [&str; 4] = [
    "owner_correction",
    "decision_with_reason",
    "owner_approval",
    "owner_request_paid_off",
];

/// A candidate that passed, with every default filled in and the text squashed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub kind: String,
    pub signal: String,
    pub reach: String,
    pub weight: String,
    pub form: String,
    pub claim: String,
    pub context: String,
    pub evidence: String,
    pub same_as: Option<String>,
}

/// A candidate that did not, as it was after the identical-claim link, with the reason.
#[derive(Debug, Clone, PartialEq)]
pub struct Dropped {
    pub candidate: PyValue,
    pub reason: &'static str,
}

fn norm(s: &str) -> String {
    squash(s).to_lowercase()
}

fn string(item: &PyValue, key: &str) -> Option<String> {
    item.get(key)
        .and_then(text)
        .map(std::borrow::Cow::into_owned)
}

/// `item.get(key)` where JSON null reads as absent (`is None`).
fn set<'a>(item: &'a PyValue, key: &str) -> Option<&'a PyValue> {
    item.get(key).filter(|v| !matches!(v, PyValue::Null))
}

/// The value of `key` as text, or the default when the key is absent; `None` for a value that is no text.
fn enum_value(item: &PyValue, key: &str, default: Option<&'static str>) -> Option<String> {
    match item.get(key) {
        Some(value) => text(value).map(std::borrow::Cow::into_owned),
        None => default.map(str::to_owned),
    }
}

fn field_reason(item: &PyValue) -> &'static str {
    let fields: [(&str, Option<&'static str>, &[&str]); 5] = [
        ("kind", None, &KINDS),
        ("signal", None, &SIGNALS),
        ("reach", Some("project"), &REACHES),
        ("weight", Some("medium"), &WEIGHTS),
        ("form", Some("recommendation"), &FORMS),
    ];
    for (key, default, allowed) in fields {
        if !enum_value(item, key, default).is_some_and(|v| allowed.contains(&v.as_str())) {
            return key;
        }
    }
    let general = enum_value(item, "reach", Some("project")).as_deref() == Some("general");
    if string(item, "kind").as_deref() == Some("decision") && general {
        return "a decision is a project record";
    }
    ""
}

/// How much two claims share, from either side: a hedged candidate is longer than the record it repeats.
fn overlap(claim: &str, other: &str) -> f64 {
    let (a, b) = (token_set(claim), token_set(other));
    containment(&terms(&a), &b).max(containment(&terms(&b), &a))
}

fn link_reason(item: &PyValue, handles: &HashMap<&str, &str>) -> &'static str {
    let same_as = set(item, "same_as");
    let linked = match same_as {
        None => None,
        Some(value) => match text(value) {
            Some(handle) if handles.contains_key(handle.as_ref()) => Some(handle.into_owned()),
            _ => return "same_as",
        },
    };
    let Some(claim) = string(item, "claim") else {
        return "claim length";
    };
    if !(CLAIM_MIN..=CLAIM_MAX).contains(&squash(&claim).chars().count()) {
        return "claim length";
    }
    if let Some(handle) = linked
        && overlap(&claim, handles[handle.as_str()]) < SAME_AS_MIN
    {
        return "same_as mismatch";
    }
    ""
}

fn evidence_reason(item: &PyValue, bodies: &[(String, String)]) -> &'static str {
    let evidence = string(item, "evidence")
        .map(|e| squash(&e))
        .unwrap_or_default();
    let hits: Vec<&str> = if evidence.chars().count() >= EVIDENCE_MIN {
        bodies
            .iter()
            .filter(|(_, body)| body.contains(&evidence))
            .map(|(key, _)| key.as_str())
            .collect()
    } else {
        Vec::new()
    };
    if hits.is_empty() {
        return "evidence not in the transcript";
    }
    let signal = string(item, "signal").unwrap_or_default();
    if OWNER_SIGNALS.contains(&signal.as_str()) && !hits.iter().any(|k| k.starts_with("OWNER")) {
        return "evidence is not the owner's words";
    }
    ""
}

fn repeat_reason(
    item: &PyValue,
    recorded: &HashSet<String>,
    sighted: &HashSet<String>,
) -> &'static str {
    if let Some(same_as) = string(item, "same_as") {
        return if sighted.contains(&same_as) {
            "same_as repeated"
        } else {
            ""
        };
    }
    let claim = string(item, "claim").unwrap_or_default();
    if recorded.contains(&norm(&claim)) {
        "already recorded"
    } else {
        ""
    }
}

/// A claim a parent's claim contains, or one that contains a LONG parent claim, is what the session read there,
/// not a finding. A short parent claim inside a longer new finding is no echo: the finding adds to it.
fn echo_reason(item: &PyValue, parents: &[String]) -> &'static str {
    let claim = terms(&token_set(&string(item, "claim").unwrap_or_default()));
    for parent in parents {
        let theirs = terms(&token_set(parent));
        if containment(&claim, &theirs) >= STRONG
            || (theirs.len() >= ECHO_LONG_PARENT_TERMS && containment(&theirs, &claim) >= STRONG)
        {
            return "echo of a parent record";
        }
    }
    ""
}

fn reason(
    item: &PyValue,
    bodies: &[(String, String)],
    recorded: &HashSet<String>,
    handles: &HashMap<&str, &str>,
    sighted: &HashSet<String>,
) -> &'static str {
    if !matches!(item, PyValue::Dict(_)) {
        return "not an object";
    }
    [
        field_reason(item),
        link_reason(item, handles),
        evidence_reason(item, bodies),
        repeat_reason(item, recorded, sighted),
    ]
    .into_iter()
    .find(|r| !r.is_empty())
    .unwrap_or("")
}

/// The handle of the record a claim repeats exactly. The same claim in a project record and a global one links to
/// the global one: sightings are counted there.
fn by_claim(handles: &[(String, String)]) -> HashMap<String, &str> {
    let mut found: HashMap<String, &str> = HashMap::new();
    for (handle, claim) in handles {
        let key = norm(claim);
        if !found.contains_key(&key) || handle.starts_with("g:") {
            found.insert(key, handle);
        }
    }
    found
}

/// An identical claim is one more sighting of the project's record, not a new one.
fn link_identical(candidate: &PyValue, by_claim: &HashMap<String, &str>) -> PyValue {
    let PyValue::Dict(pairs) = candidate else {
        return candidate.clone();
    };
    let identical = string(candidate, "claim").and_then(|c| by_claim.get(&norm(&c)).copied());
    let Some(handle) = identical.filter(|_| set(candidate, "same_as").is_none()) else {
        return candidate.clone();
    };
    let mut pairs = pairs.clone();
    let value = PyValue::Str(handle.to_owned());
    match pairs.iter_mut().find(|(k, _)| k == "same_as") {
        Some(slot) => slot.1 = value,
        None => pairs.push(("same_as".to_owned(), value)),
    }
    PyValue::Dict(pairs)
}

fn kept_entry(item: &PyValue) -> Kept {
    let get = |key: &str, default: &str| string(item, key).unwrap_or_else(|| default.to_owned());
    let context = string(item, "context")
        .map(|c| squash(&c).chars().take(CONTEXT_LIMIT).collect())
        .unwrap_or_default();
    Kept {
        kind: get("kind", ""),
        signal: get("signal", ""),
        reach: get("reach", "project"),
        weight: get("weight", "medium"),
        form: get("form", "recommendation"),
        claim: squash(&get("claim", "")),
        context,
        evidence: squash(&get("evidence", "")),
        same_as: string(item, "same_as"),
    }
}

/// Split candidates into kept and dropped. `handles` maps `m:<handle>` or `g:<handle>` to the claim of a memory
/// that a candidate may name in `same_as` as one more sighting, in the order the caller listed them; `parents` are
/// the claims the parent folders hold, which no candidate may repeat (dropped, nothing counted).
#[must_use]
pub fn validate(
    candidates: &PyValue,
    extract_text: &str,
    recorded: &[String],
    handles: &[(String, String)],
    parents: &[String],
) -> (Vec<Kept>, Vec<Dropped>) {
    let PyValue::List(items) = candidates else {
        let dropped = Dropped {
            candidate: candidates.clone(),
            reason: "not a list",
        };
        return (Vec::new(), vec![dropped]);
    };
    let bodies = bodies(extract_text);
    let done: HashSet<String> = recorded.iter().map(|r| norm(r)).collect();
    let linked = by_claim(handles);
    let known: HashMap<&str, &str> = handles
        .iter()
        .map(|(h, c)| (h.as_str(), c.as_str()))
        .collect();
    let (mut kept, mut dropped): (Vec<Kept>, Vec<Dropped>) = (Vec::new(), Vec::new());
    let mut sighted: HashSet<String> = HashSet::new();
    for candidate in items {
        let item = link_identical(candidate, &linked);
        let why = if kept.len() >= MAX_CANDIDATES {
            "over the limit"
        } else {
            match reason(&item, &bodies, &done, &known, &sighted) {
                "" => echo_reason(&item, parents),
                found => found,
            }
        };
        if !why.is_empty() {
            dropped.push(Dropped {
                candidate: item,
                reason: why,
            });
            continue;
        }
        if let Some(same_as) = string(&item, "same_as") {
            sighted.insert(same_as);
        }
        kept.push(kept_entry(&item));
    }
    (kept, dropped)
}
