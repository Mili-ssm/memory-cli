//! `.settle-state.json` as `verdicts.load_state` reads it and `jobs.write_json` writes it: `json.dumps` with the
//! default separators and `ensure_ascii=True`, keys in the order Python's dict keeps them.
//!
//! The port writes back only what it can byte for byte: an object with unique keys whose numbers are integers of 64
//! bits or floats in the form Python prints, with no boolean anywhere. A state that is a state to Python but not to
//! this port is [`Unreadable`] to [`State::parse`], and [`bad_text`] says what Python does with it.
//!
//! What stays handed over, and why (the rest is answered natively, the refusals with Python's words):
//! - *byte-exact*: the text of a JSON syntax error in the state (`Expecting ',' delimiter: line 1 column 9 ...`):
//!   the behavior (exit 2, nothing changed) is ported, only the `CPython` `JSONDecodeError` wording is not (Task 12y).
//! - *unported*: a state that parses for Python only (NaN, Infinity, a number or escape out of range, deep nesting)
//!   and a valid state this port cannot write back as Python does (a boolean, an integer past 64 bits, a repeated
//!   key, a float Python prints in another form): they need a JSON value model like Python's.

use super::STATE_NAME;
use crate::files::{code_points, decode_utf8, io_error};
use crate::memories::{Outcome, defer_byte_exact, done};
use crate::py::json::{self as py_json, Mode, parse};
use crate::py::repr::repr_float;
use crate::py::universal_newlines;
use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use std::collections::HashSet;
use std::fmt::{self, Write as _};
use std::io::ErrorKind;
use std::path::Path;

/// A state this port does not read as Python does.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::session::settle) struct Unreadable;

/// A JSON value as Python builds it from the state file; an object keeps its keys in file order.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::session::settle) enum Json {
    Null,
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

struct JsonVisitor;

impl<'de> Visitor<'de> for JsonVisitor {
    type Value = Json;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("null, a number, a string, a list or an object")
    }

    fn visit_unit<E: Error>(self) -> Result<Json, E> {
        Ok(Json::Null)
    }

    fn visit_i64<E: Error>(self, value: i64) -> Result<Json, E> {
        Ok(Json::Int(value))
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<Json, E> {
        i64::try_from(value)
            .map(Json::Int)
            .map_err(|_| E::custom("an integer past 64 bits"))
    }

    fn visit_f64<E: Error>(self, value: f64) -> Result<Json, E> {
        Ok(Json::Float(value))
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<Json, E> {
        Ok(Json::Str(value.to_owned()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(Json::List(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
        let mut pairs: Vec<(String, Json)> = Vec::new();
        while let Some((key, value)) = map.next_entry::<String, Json>()? {
            if pairs.iter().any(|(seen, _)| *seen == key) {
                return Err(A::Error::custom("a repeated key"));
            }
            pairs.push((key, value));
        }
        Ok(Json::Obj(pairs))
    }
}

impl<'de> Deserialize<'de> for Json {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(JsonVisitor)
    }
}

impl Json {
    /// Every float prints as `tokens` (the number tokens of the text) spell it: a float whose `repr` is such a token
    /// is read and written back as Python does.
    fn floats_as_python(&self, tokens: &HashSet<&str>) -> bool {
        match self {
            Json::Float(number) => tokens.contains(repr_float(*number).as_str()),
            Json::List(items) => items.iter().all(|item| item.floats_as_python(tokens)),
            Json::Obj(pairs) => pairs.iter().all(|(_, item)| item.floats_as_python(tokens)),
            Json::Null | Json::Int(_) | Json::Str(_) => true,
        }
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Int(number) => {
                let _ = write!(out, "{number}");
            }
            Json::Float(number) => out.push_str(&repr_float(*number)),
            Json::Str(text) => py_json::write_string(out, text, Mode::AsciiSurrogateEscape),
            Json::List(items) => {
                out.push('[');
                for (at, item) in items.iter().enumerate() {
                    if at > 0 {
                        out.push_str(", ");
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Obj(pairs) => {
                out.push('{');
                for (at, (key, item)) in pairs.iter().enumerate() {
                    if at > 0 {
                        out.push_str(", ");
                    }
                    py_json::write_string(out, key, Mode::AsciiSurrogateEscape);
                    out.push_str(": ");
                    item.write(out);
                }
                out.push('}');
            }
        }
    }

    /// A list of texts.
    pub(in crate::session::settle) fn strings<S: AsRef<str>>(
        items: impl IntoIterator<Item = S>,
    ) -> Json {
        Json::List(
            items
                .into_iter()
                .map(|item| Json::Str(item.as_ref().to_owned()))
                .collect(),
        )
    }
}

/// The runs of number characters of JSON text outside its strings.
fn number_tokens(text: &str) -> HashSet<&str> {
    let mut tokens = HashSet::new();
    let (mut in_string, mut escaped, mut start) = (false, false, None);
    for (at, c) in text.char_indices() {
        let in_number = !in_string && matches!(c, '0'..='9' | '.' | 'e' | 'E' | '+' | '-');
        match (in_number, start) {
            (true, None) => start = Some(at),
            (false, Some(begin)) => {
                tokens.insert(&text[begin..at]);
                start = None;
            }
            _ => {}
        }
        if in_string {
            in_string = escaped || c != '"';
            escaped = !escaped && c == '\\';
        } else {
            in_string = c == '"';
        }
    }
    if let Some(begin) = start {
        tokens.insert(&text[begin..]);
    }
    tokens
}

/// The settle state: the keys of its object in Python's order.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::session::settle) struct State(Vec<(String, Json)>);

impl State {
    /// The first use: every stem that is not in quarantine counts as judged (`load_state`).
    pub(in crate::session::settle) fn first_use(judged: &[String]) -> Self {
        Self(vec![
            ("judged".to_owned(), Json::strings(judged)),
            ("last_apply".to_owned(), Json::Null),
            ("acked".to_owned(), Json::Int(0)),
            ("offered".to_owned(), Json::Null),
        ])
    }

    /// The state in `text` (read as text mode reads a file).
    ///
    /// # Errors
    /// [`Unreadable`] unless it is an object with a list of judged texts that this port writes back as Python does.
    pub(in crate::session::settle) fn parse(text: &str) -> Result<Self, Unreadable> {
        let Ok(Json::Obj(pairs)) = serde_json::from_str::<Json>(text) else {
            return Err(Unreadable);
        };
        let state = Self(pairs);
        let judged_texts = matches!(
            state.get("judged"),
            Some(Json::List(items)) if items.iter().all(|item| matches!(item, Json::Str(_)))
        );
        let tokens = number_tokens(text);
        let as_python = state
            .0
            .iter()
            .all(|(_, item)| item.floats_as_python(&tokens));
        if judged_texts && as_python {
            Ok(state)
        } else {
            Err(Unreadable)
        }
    }

    pub(in crate::session::settle) fn get(&self, key: &str) -> Option<&Json> {
        self.0.iter().find(|(name, _)| name == key).map(|(_, v)| v)
    }

    /// `state[key] = value`: a key that is there keeps its place.
    pub(in crate::session::settle) fn set(&mut self, key: &str, value: Json) {
        match self.0.iter_mut().find(|(name, _)| name == key) {
            Some((_, slot)) => *slot = value,
            None => self.0.push((key.to_owned(), value)),
        }
    }

    /// The judged stems (the list is checked at parse).
    pub(in crate::session::settle) fn judged(&self) -> Vec<&str> {
        match self.get("judged") {
            Some(Json::List(items)) => items
                .iter()
                .filter_map(|item| match item {
                    Json::Str(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// `json.dumps(state)`, the bytes `jobs.write_json` writes.
    pub(in crate::session::settle) fn dumps(&self) -> String {
        let mut out = String::new();
        Json::Obj(self.0.clone()).write(&mut out);
        out
    }
}

/// `sorted(texts)` by code points, each once.
pub(in crate::session::settle) fn sorted_unique(mut texts: Vec<String>) -> Vec<String> {
    texts.sort_by(|a, b| code_points(a).cmp(code_points(b)));
    texts.dedup();
    texts
}

/// The state file: the state, or the first use when there is no file.
pub(in crate::session::settle) enum Stored {
    Existing(State),
    FirstUse,
}

/// `mem: <message>` on stderr, exit 2: what `cmd_settle` prints for an `OSError` or `ValueError`.
pub(in crate::session::settle) fn refusal(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// `load_state`'s `ValueError` for a file it cannot read: nothing is changed.
fn cannot_be_read(why: &str) -> Outcome {
    refusal(&format!(
        "{STATE_NAME} cannot be read ({why}): nothing was changed; repair or remove it by hand"
    ))
}

/// The state file's text as `path.read_text(encoding="utf-8")` reads it (symlinks followed), `None` when
/// `path.exists()` is false (no file, or a link to nothing: the first use).
///
/// # Errors
/// The refusal Python prints when the file exists and cannot be read as text.
pub(in crate::session::settle) fn read_text(folder: &Path) -> Result<Option<String>, Outcome> {
    let path = folder.join(STATE_NAME);
    match std::fs::metadata(&path) {
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(_) => return defer_byte_exact("a stat Python raises on"),
        Ok(_) => {}
    }
    let bytes =
        std::fs::read(&path).map_err(|error| cannot_be_read(&io_error(&path, &error).message))?;
    let text = decode_utf8(bytes).map_err(|error| cannot_be_read(&error.message))?;
    Ok(Some(universal_newlines(&text)))
}

/// What Python does with a state text that is not held as a [`State`]: the refusal it prints, or the hand-over.
///
/// The refusals are the ones with fixed words: a byte order mark, an empty text, a JSON value that is no state.
/// The text of a JSON syntax error is the one thing left to Python (the behavior, exit code and untouched files are
/// already as Python's).
pub(in crate::session::settle) fn bad_text(text: &str) -> Outcome {
    if text.starts_with('\u{feff}') {
        return cannot_be_read(
            "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)",
        );
    }
    if text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r')) {
        let at = text.chars().count();
        let line = text.matches('\n').count() + 1;
        let column = match text
            .chars()
            .collect::<Vec<_>>()
            .iter()
            .rposition(|c| *c == '\n')
        {
            Some(last) => at - last,
            None => at + 1,
        };
        return cannot_be_read(&format!(
            "Expecting value: line {line} column {column} (char {at})"
        ));
    }
    match parse(text) {
        Ok(Some(Value::Object(state))) if matches!(state.get("judged"), Some(Value::Array(_))) => {
            Outcome::unported(
                "a settle state this port cannot write back as Python does (a boolean, a number past 64 bits, a repeated key, a float Python prints otherwise)",
            )
        }
        Ok(Some(_)) => refusal(&format!(
            "{STATE_NAME} has no list of judged memories: nothing was changed; repair or remove it by hand"
        )),
        Ok(None) => Outcome::byte_exact("the text of a JSON syntax error in the settle state"),
        Err(_) => Outcome::unported(
            "a settle state with NaN, Infinity, a number or escape out of range, or nesting too deep for this port's JSON reader",
        ),
    }
}

pub(in crate::session::settle) fn read_state(folder: &Path) -> Result<Stored, Outcome> {
    let Some(text) = read_text(folder)? else {
        return Ok(Stored::FirstUse);
    };
    State::parse(&text)
        .map(Stored::Existing)
        .map_err(|Unreadable| bad_text(&text))
}

#[cfg(test)]
mod tests {
    use super::Json;

    #[test]
    fn the_stand_in_of_an_invalid_byte_is_one_lone_surrogate() {
        let mut out = String::new();
        Json::Obj(vec![("\u{10ffe9}".into(), Json::Str("\u{10ffe9}".into()))]).write(&mut out);
        assert_eq!(out, r#"{"\udce9": "\udce9"}"#);
    }
}
