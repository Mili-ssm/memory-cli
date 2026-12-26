//! `split._proposal`: the JSON file of a proposal, read as Python reads it.
//!
//! A file that cannot be opened, one that is not UTF-8 and the three shapes Python refuses in its own words are
//! printed with exit 2, as is text that is not strict JSON (Python also accepts `NaN` and deeper nesting).

use super::refusal;
use crate::files;
use crate::memories::Outcome;
use crate::py;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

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
        return refusal("the proposal file is not valid JSON");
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

/// `_proposal(path)`: reads the file and parses it. A file that cannot be opened or is not UTF-8 is refused with
/// Python's text.
pub(super) fn read(file: &str) -> Result<Proposal, Outcome> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) => return refusal(&files::io_error(Path::new(file), &error).message),
    };
    match files::decode_utf8(bytes) {
        Ok(text) => parse(&py::universal_newlines(&text)),
        Err(error) => refusal(&error.message),
    }
}

#[cfg(test)]
mod tests {
    use super::{Outcome, parse, read};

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

    fn read_said(name: &str) -> (i32, String) {
        match read(name) {
            Err(Outcome::Done { stderr, code, .. }) => (code, stderr),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_refused_with_pythons_text() {
        let (code, text) = read_said("no-such-proposal.json");
        assert_eq!(code, 2);
        assert_eq!(
            text,
            "mem: [Errno 2] No such file or directory: 'no-such-proposal.json'\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_is_not_utf8_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let binary = dir.path().join("b.json");
        std::fs::write(&binary, b"{\"a\": \"\xff\"}").expect("file");
        let (_, text) = read_said(binary.to_str().expect("utf-8"));
        assert_eq!(
            text,
            "mem: 'utf-8' codec can't decode byte 0xff in position 7: invalid start byte\n"
        );
    }

    #[test]
    fn text_that_is_not_strict_json_is_refused() {
        for text in ["{\"a\": NaN}", "{"] {
            assert_eq!(said(text), "mem: the proposal file is not valid JSON\n");
        }
    }
}
