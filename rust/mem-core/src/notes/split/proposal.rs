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

#[cfg(test)]
mod tests {
    use super::{Outcome, parse};

    const FULL: &str = r#"{"part": "s:a#b", "topic": "t", "parent_text": "p", "child_heading": "h",
        "child_text": "c", "expected": {"x.md": "ab", "y.md": null}}"#;

    fn said(text: &str) -> String {
        match parse(text) {
            Err(Outcome::Done { stderr, code, .. }) => {
                assert_eq!(code, 2);
                stderr
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_whole_proposal_is_read() {
        let proposal = parse(FULL).expect("a proposal");
        assert_eq!(proposal.topic, "t");
        assert_eq!(proposal.expected["y.md"], None);
        assert_eq!(proposal.expected["x.md"].as_deref(), Some("ab"));
    }

    #[test]
    fn the_three_shapes_python_words_are_refused_with_its_text() {
        let fields = "mem: proposal must contain exactly the candidate proposal fields\n";
        assert_eq!(said("[]"), fields);
        assert_eq!(said(&FULL.replace("\"topic\": \"t\", ", "")), fields);
        let strings = said(&FULL.replace("\"p\"", "1"));
        assert_eq!(strings, "mem: proposal text fields must be strings\n");
        let expected = said(&FULL.replace("\"ab\"", "1"));
        assert_eq!(
            expected,
            "mem: expected must map paths to digests or null\n"
        );
    }

    #[test]
    fn json_python_reads_differently_is_left_to_python() {
        assert!(matches!(parse("{\"a\": NaN}"), Err(Outcome::Defer(_))));
        assert!(matches!(parse("{"), Err(Outcome::Defer(_))));
    }
}
