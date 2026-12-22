//! What the unattended synthesis split decides without a model or a process (`entry/split_auto.py`): the answer
//! of a session, the digest the checker is asked to approve, the candidate lines of `mem curate --notes`, the intent
//! and declined files, the receipt of a group and the claim of a moved note. The sessions, the `mem` calls and the
//! writes stay with the driver (`mem/src/driver/split`).
//!
//! State on disk is Python's, byte for byte, so either version finishes a run the other began: `intent.json` and
//! `declined.json` in the state folder, `<run>/proposal.json` in the run folder.

use crate::files::body::read_text;
use crate::frontmatter;
use crate::platform::safe_io::{self, SafeIoError};
use crate::py::json::Mode;
use crate::py::json::dump::{Layout, dumps_with};
use crate::py::json::value::{PyValue, parse_value};
use crate::py::{self, PyError};
use crate::yaml::{self, Profile, Value, python::str_of};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const INTENT_FILE: &str = "intent.json";
pub const DECLINED_FILE: &str = "declined.json";
pub const EDITOR_KEYS: [&str; 3] = ["parent_text", "child_heading", "child_text"];
pub const CHECKER_KEYS: [&str; 2] = ["digest", "verdict"];
pub const APPROVE: &str = "approve";
/// The line that opens the candidates in the output of `mem curate --notes`.
const CANDIDATES_HEADER: &str = "synthesis split candidates";
const FENCE: &str = "```";

/// `undo_command`: how the owner takes a committed group back.
#[must_use]
pub fn undo_command(group: &str) -> String {
    format!("mem synthesis split --undo {group}")
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// `hashlib.sha256(data).hexdigest()`.
#[must_use]
pub fn file_digest(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}

/// `digest_of`: SHA-256 of the canonical JSON (sorted keys, compact, non-ASCII kept) of the proposal the checker is
/// asked to approve.
#[must_use]
pub fn digest_of(case: &PyValue) -> String {
    let text = dumps_with(case, Mode::Utf8, Layout::default().sorted().compact());
    sha256_hex(text.as_bytes())
}

/// `json_object`: the answer as a JSON object with exactly `keys` and only text values, in the order the answer
/// gives them (a repeated key keeps its first place and its last value); `None` otherwise. One fence around the
/// object is allowed. A text this port cannot read is `None` as well, so nothing is applied on it.
#[must_use]
pub fn json_object(answer: &str, keys: &[&str]) -> Option<Vec<(String, String)>> {
    let mut text = py::strip(answer);
    if text.starts_with(FENCE) {
        let inside = text.split_once('\n').map_or("", |(_, rest)| rest);
        text = py::strip(inside.rfind(FENCE).map_or(inside, |at| &inside[..at]));
    }
    let Ok(Some(PyValue::Dict(pairs))) = parse_value(text) else {
        return None;
    };
    if pairs.len() != keys.len() || !keys.iter().all(|key| pairs.iter().any(|(k, _)| k == key)) {
        return None;
    }
    pairs
        .into_iter()
        .map(|(key, value)| match value {
            PyValue::Str(text) => Some((key, text)),
            _ => None,
        })
        .collect()
}

/// `candidate_lines`: the `(part, topic)` of each line of `s:PART TOPIC N notes` below the header of the listing, up
/// to the first line that is not one.
#[must_use]
pub fn candidate_lines(stdout: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut listing = false;
    for line in py::splitlines(stdout) {
        if py::strip(line) == CANDIDATES_HEADER {
            listing = true;
        } else if listing {
            match candidate_of(line) {
                Some(pair) => found.push(pair),
                None => break,
            }
        }
    }
    found
}

/// `CANDIDATE_LINE`: `\s+s:(\S+)\s+(\S+)\s+\d+ notes`, the whole line. Python's `\d` also takes other scripts' digits;
/// the listing prints ASCII ones.
fn candidate_of(line: &str) -> Option<(String, String)> {
    let counted = line.strip_suffix(" notes")?;
    if !counted.starts_with(py::is_space) || counted.ends_with(py::is_space) {
        return None;
    }
    let mut words = counted.split(py::is_space).filter(|word| !word.is_empty());
    let (first, topic, count) = (words.next()?, words.next()?, words.next()?);
    let part = first.strip_prefix("s:").filter(|part| !part.is_empty())?;
    let digits = !count.is_empty() && count.bytes().all(|b| b.is_ascii_digit());
    (digits && words.next().is_none()).then(|| (part.to_owned(), topic.to_owned()))
}

/// `GROUP`: 32 lowercase hexadecimal digits.
fn is_group(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The intent file: a group reserved before an apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub group: String,
    pub part: String,
    pub topic: String,
    pub digest: String,
}

impl Intent {
    /// `json.dumps(intent)`: what Python writes.
    #[must_use]
    pub fn text(&self) -> String {
        let text = |value: &str| PyValue::Str(value.to_owned());
        let pairs = [
            ("group", &self.group),
            ("part", &self.part),
            ("topic", &self.topic),
            ("digest", &self.digest),
        ];
        let dict = PyValue::Dict(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), text(value)))
                .collect(),
        );
        dumps_with(&dict, Mode::Ascii, Layout::default())
    }
}

/// An intent file that is there and cannot be used: the run keeps it for the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

/// `read_intent`: the intent in `folder`, `None` when there is no file.
///
/// # Errors
/// [`Malformed`] for a file that cannot be read, is no JSON object, or has a group that is no 32 hex digits or a
/// part, topic or digest that is no text.
pub fn read_intent(folder: &Path) -> Result<Option<Intent>, Malformed> {
    let bytes = match std::fs::read(folder.join(INTENT_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Malformed),
    };
    parse_intent(&bytes).map(Some).ok_or(Malformed)
}

fn parse_intent(bytes: &[u8]) -> Option<Intent> {
    let data = parse_value(std::str::from_utf8(bytes).ok()?).ok()??;
    let field = |key: &str| match data.get(key) {
        Some(PyValue::Str(text)) => Some(text.clone()),
        _ => None,
    };
    let group = field("group").filter(|group| is_group(group))?;
    Some(Intent {
        group,
        part: field("part")?,
        topic: field("topic")?,
        digest: field("digest")?,
    })
}

fn key_error(name: &str) -> PyError {
    PyError::new("KeyError", format!("'{name}'"))
}

/// `decline_key`: `{part, topic, expected}` of the candidate's proposal.
///
/// # Errors
/// Python's `KeyError` for a candidate with no `proposal` or one of the three keys.
pub fn decline_key(info: &PyValue) -> Result<PyValue, PyError> {
    let base = info.get("proposal").ok_or_else(|| key_error("proposal"))?;
    let mut pairs = Vec::new();
    for key in ["part", "topic", "expected"] {
        let value = base.get(key).ok_or_else(|| key_error(key))?;
        pairs.push((key.to_owned(), value.clone()));
    }
    Ok(PyValue::Dict(pairs))
}

/// `declined`: the objects of the list in `declined.json`; empty for a missing, unreadable or other file.
///
/// # Errors
/// The words of a text Python reads and this port cannot hold (the caller records a failure and pays for nothing).
pub fn read_declined(folder: &Path) -> Result<Vec<PyValue>, String> {
    let Some(text) = std::fs::read(folder.join(DECLINED_FILE))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Ok(Vec::new());
    };
    match parse_value(&text) {
        Ok(Some(PyValue::List(items))) => Ok(items
            .into_iter()
            .filter(|item| matches!(item, PyValue::Dict(_)))
            .collect()),
        Ok(_) => Ok(Vec::new()),
        Err(why) => Err(format!(
            "{DECLINED_FILE} holds JSON this build cannot read: {}",
            why.0
        )),
    }
}

/// `key in declined`: Python compares the dicts whatever the order of their keys.
#[must_use]
pub fn is_declined(declined: &[PyValue], key: &PyValue) -> bool {
    let wanted = digest_of(key);
    declined.iter().any(|seen| digest_of(seen) == wanted)
}

/// `json.dumps([*declined, key])`: the new content of `declined.json`.
#[must_use]
pub fn declined_text(mut declined: Vec<PyValue>, key: PyValue) -> String {
    declined.push(key);
    dumps_with(&PyValue::List(declined), Mode::Ascii, Layout::default())
}

/// The state in a group's receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receipt {
    Applied,
    Undone,
}

/// `receipt_state`: the state in `<store>/.split-history/<group>.json`; `None` when there is no receipt.
///
/// # Errors
/// The words of a receipt that is unreadable, has another state, or lies under a link.
pub fn receipt_state(store: &Path, group: &str) -> Result<Option<Receipt>, String> {
    let path = store.join(".split-history").join(format!("{group}.json"));
    match safe_io::refuse_symlink_chain(store, &path) {
        Ok(()) => {}
        Err(SafeIoError::Unsafe(why) | SafeIoError::TooLarge(why)) => return Err(why),
        Err(SafeIoError::Io(error)) => return Err(error.to_string()),
    }
    if !path.exists() {
        return Ok(None);
    }
    let unreadable = || format!("split receipt of group {group} is unreadable");
    let text = std::fs::read(&path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(unreadable)?;
    let data = parse_value(&text).ok().flatten().ok_or_else(unreadable)?;
    match data.get("state") {
        Some(PyValue::Str(state)) if state == "applied" => Ok(Some(Receipt::Applied)),
        Some(PyValue::Str(state)) if state == "undone" => Ok(Some(Receipt::Undone)),
        _ => Err(unreadable()),
    }
}

/// `json.loads(status.stdout).get("pending")`, as a truth value.
///
/// # Errors
/// The words of an output that is no JSON object.
pub fn status_pending(stdout: &str) -> Result<bool, String> {
    match parse_value(stdout) {
        Ok(Some(data @ PyValue::Dict(_))) => Ok(data.get("pending").is_some_and(PyValue::truthy)),
        _ => Err("--status did not print a JSON object".to_owned()),
    }
}

/// `str(meta.get("claim", ""))` of the note at `path`, except that an empty `claim:` is an empty text, not `None`.
///
/// # Errors
/// The words of a note that cannot be read or has no frontmatter mapping.
pub fn claim_of(path: &Path) -> Result<String, String> {
    let text = read_text(path)?;
    let parts = text
        .starts_with("---\n")
        .then(|| frontmatter::split(&text))
        .flatten()
        .ok_or_else(|| format!("{} has no frontmatter block", path.display()))?;
    let meta = yaml::load(&parts.head(), Profile::Hub).map_err(|error| error.to_string())?;
    let Value::Map(pairs) = meta else {
        return Err(format!(
            "the frontmatter of {} is no mapping",
            path.display()
        ));
    };
    let claim = pairs
        .iter()
        .find(|(key, _)| *key == Value::Str("claim".to_owned()));
    Ok(match claim {
        None | Some((_, Value::Null)) => String::new(),
        Some((_, value)) => str_of(value),
    })
}

#[cfg(test)]
mod tests {
    use super::{Intent, candidate_lines, declined_text, digest_of, json_object};
    use crate::py::json::value::{PyValue, parse_value};
    use sha2::{Digest, Sha256};

    #[test]
    fn the_digest_hashes_sorted_compact_json_with_non_ascii_kept() {
        let case = parse_value(r#"{"topic":"t","part":"p","parent_text":"a","child_heading":"h","child_text":"c\u00e9"}"#)
            .unwrap()
            .unwrap();
        let want = Sha256::digest(
            "{\"child_heading\":\"h\",\"child_text\":\"cé\",\"parent_text\":\"a\",\"part\":\"p\",\"topic\":\"t\"}".as_bytes(),
        );
        assert_eq!(digest_of(&case), format!("{want:x}"));
    }

    #[test]
    fn an_answer_is_an_object_with_exactly_the_keys_and_text_values() {
        let keys = ["digest", "verdict"];
        let ok = r#"{"digest": "d", "verdict": "approve"}"#;
        assert_eq!(json_object(ok, &keys).unwrap()[1].1, "approve");
        assert!(json_object(&format!("```json\n{ok}\n```"), &keys).is_some());
        for bad in [
            r#"{"digest": "d"}"#,
            r#"{"digest": "d", "verdict": 1}"#,
            r#"{"digest": "d", "verdict": "a", "x": "y"}"#,
            "[]",
            "prose",
        ] {
            assert!(json_object(bad, &keys).is_none(), "{bad}");
        }
        assert_eq!(
            json_object(r#"{"digest":"é","verdict":"ü"}"#, &keys).unwrap()[0].1,
            "é"
        );
    }

    #[test]
    fn candidates_stop_at_the_first_line_that_is_not_one() {
        let out = "x\nsynthesis split candidates\n  s:p#a topic 3 notes\n  s:q topic2 12 notes\nother\n  s:z t 1 notes\n";
        assert_eq!(
            candidate_lines(out),
            [
                ("p#a".into(), "topic".into()),
                ("q".into(), "topic2".into())
            ]
        );
        assert_eq!(
            candidate_lines("synthesis split candidates\ns:a b 1 notes\n").len(),
            0
        );
    }

    #[test]
    fn the_intent_and_declined_texts_are_pythons() {
        let intent = Intent {
            group: "a".into(),
            part: "p".into(),
            topic: "t".into(),
            digest: "d".into(),
        };
        assert_eq!(
            intent.text(),
            r#"{"group": "a", "part": "p", "topic": "t", "digest": "d"}"#
        );
        let key = PyValue::Dict(vec![("part".into(), PyValue::Str("é".into()))]);
        assert_eq!(declined_text(vec![], key), r#"[{"part": "\u00e9"}]"#);
    }
}
