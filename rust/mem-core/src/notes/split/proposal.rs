//! `split._proposal`: the JSON file of a proposal, read as Python reads it.
//!
//! A file that is not UTF-8 or not JSON as this port parses it (Python accepts more: `NaN`, deeper nesting) is
//! [`Outcome::Defer`]; the three shapes Python refuses in its own words are printed with exit 2.

use super::refusal;
use crate::memories::{Outcome, defer};
use crate::py;
use serde_json::Value;
use std::collections::BTreeMap;

const KEYS: [&str; 6] = [
    "part",
    "topic",
    "parent_text",
    "child_heading",
    "child_text",
    "expected",
];

/// `split_plan.SplitProposal`.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Proposal {
    pub part: String,
    pub topic: String,
    pub parent_text: String,
    pub child_heading: String,
    pub child_text: String,
    pub expected: BTreeMap<String, Option<String>>,
}

/// The proposal in the text of the file, or the answer when it is not one.
pub(super) fn parse(text: &str) -> Result<Proposal, Outcome> {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return defer("a file Python reads differently");
    };
    let Value::Object(mut data) = value else {
        return refusal("proposal must contain exactly the candidate proposal fields");
    };
    if data.len() != KEYS.len() || KEYS.iter().any(|key| !data.contains_key(*key)) {
        return refusal("proposal must contain exactly the candidate proposal fields");
    }
    let expected = data.remove("expected").unwrap_or(Value::Null);
    let mut text_of = |key: &str| match data.remove(key) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    };
    let fields = (
        text_of("part"),
        text_of("topic"),
        text_of("parent_text"),
        text_of("child_heading"),
        text_of("child_text"),
    );
    let (Some(part), Some(topic), Some(parent_text), Some(child_heading), Some(child_text)) =
        fields
    else {
        return refusal("proposal text fields must be strings");
    };
    let expected = match expected {
        Value::Object(map) => map
            .into_iter()
            .map(|(path, digest)| match digest {
                Value::Null => Some((path, None)),
                Value::String(digest) => Some((path, Some(digest))),
                _ => None,
            })
            .collect::<Option<BTreeMap<_, _>>>(),
        _ => None,
    };
    let Some(expected) = expected else {
        return refusal("expected must map paths to digests or null");
    };
    Ok(Proposal {
        part,
        topic,
        parent_text,
        child_heading,
        child_text,
        expected,
    })
}

/// `_proposal(path)`: reads the file and parses it.
pub(super) fn read(file: &str) -> Result<Proposal, Outcome> {
    let Ok(bytes) = std::fs::read(file) else {
        return defer("a proposal file Python reads or refuses in its own words");
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return defer("a proposal file that is not UTF-8");
    };
    parse(&py::universal_newlines(&text))
}
