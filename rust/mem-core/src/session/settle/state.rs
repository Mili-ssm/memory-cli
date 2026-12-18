//! `.settle-state.json` as `verdicts.load_state` reads it and `jobs.write_json` writes it: `json.dumps` with the
//! default separators and `ensure_ascii=True`, keys in the order Python's dict keeps them.
//!
//! The state is a [`PyValue`] dict, read as `json.loads` reads it (booleans, `NaN` and the infinities, integers to 128
//! bits, a repeated key keeping its first place and last value) and written back by [`PyValue::dumps`] as
//! `json.dumps` does. A state that is a state to Python but not to this port is [`Unreadable`] to [`State::parse`],
//! and [`bad_text`] says what Python does with it.
//!
//! What stays handed over, and why (the rest is answered natively, the refusals with Python's words):
//! - *unported*: for the commands that read the state narrowly ([`State::parse`]) one whose text the value model does
//!   not hold (an integer past 128 bits, a lone surrogate escape, each named by [`Beyond`]) and a list of judged
//!   handles with a value that is no text (Python's `set` and `sorted` then depend on its type). `pending` reads
//!   it wide ([`State::parse_wide`]) and holds both.
//! - *refused*: a state nested past the bound of `syntax` is corrupt (Python reads it): a clear refusal, nothing
//!   written.

use super::STATE_NAME;
use crate::files::{code_points, decode_utf8, io_error};
use crate::memories::{Outcome, defer_byte_exact, done};
use crate::py::json::Mode;
use crate::py::json::syntax::{self, Check, TOO_DEEP};
use crate::py::json::value::{Beyond, PyValue, build, parse_value, parse_value_state};
use crate::py::universal_newlines;
use std::io::ErrorKind;
use std::path::Path;

/// A state this port does not read as Python does.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::session::settle) struct Unreadable;

/// A list of texts.
pub(in crate::session::settle) fn strings<S: AsRef<str>>(
    items: impl IntoIterator<Item = S>,
) -> PyValue {
    PyValue::List(
        items
            .into_iter()
            .map(|item| PyValue::Str(item.as_ref().to_owned()))
            .collect(),
    )
}

/// The settle state: the keys of its object in Python's order.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::session::settle) struct State(Vec<(String, PyValue)>);

impl State {
    /// The first use: every stem that is not in quarantine counts as judged (`load_state`).
    pub(in crate::session::settle) fn first_use(judged: &[String]) -> Self {
        Self(vec![
            ("judged".to_owned(), strings(judged)),
            ("last_apply".to_owned(), PyValue::Null),
            ("acked".to_owned(), PyValue::Int(0)),
            ("offered".to_owned(), PyValue::Null),
        ])
    }

    /// The state in `text` (read as text mode reads a file).
    ///
    /// # Errors
    /// [`Unreadable`] unless it is an object with a list of judged texts that this port writes back as Python does.
    pub(in crate::session::settle) fn parse(text: &str) -> Result<Self, Unreadable> {
        let Ok(Some(PyValue::Dict(pairs))) = parse_value(text) else {
            return Err(Unreadable);
        };
        let state = Self(pairs);
        match state.get("judged") {
            Some(PyValue::List(items)) if items.iter().all(|item| item.as_text().is_some()) => {
                Ok(state)
            }
            _ => Err(Unreadable),
        }
    }

    /// [`State::parse`] for the commands that keep the state as it is and write it back (`pending`): the integers
    /// past 128 bits and the lone surrogates are held ([`parse_value_state`]) and the judged list may hold values that
    /// are no texts (see [`State::judged_hashable`]).
    ///
    /// # Errors
    /// [`Unreadable`] unless it is an object with a list of judged values.
    pub(in crate::session::settle) fn parse_wide(text: &str) -> Result<Self, Unreadable> {
        match parse_value_state(text) {
            Ok(Some(PyValue::Dict(pairs))) => {
                let state = Self(pairs);
                match state.get("judged") {
                    Some(PyValue::List(_)) => Ok(state),
                    _ => Err(Unreadable),
                }
            }
            _ => Err(Unreadable),
        }
    }

    /// `set(state["judged"])` works: no judged value is a list or an object (Python raises `TypeError` on one).
    pub(in crate::session::settle) fn judged_hashable(&self) -> bool {
        match self.get("judged") {
            Some(PyValue::List(items)) => items
                .iter()
                .all(|item| !matches!(item, PyValue::List(_) | PyValue::Dict(_))),
            _ => false,
        }
    }

    /// Whether every judged value is a text (what `apply` and `undo` read).
    pub(in crate::session::settle) fn judged_all_texts(&self) -> bool {
        match self.get("judged") {
            Some(PyValue::List(items)) => items.iter().all(|item| item.code_points().is_some()),
            _ => false,
        }
    }

    /// The judged texts as code points, a lone surrogate among them (what `sorted` compares).
    pub(in crate::session::settle) fn judged_points(&self) -> Vec<Vec<u32>> {
        match self.get("judged") {
            Some(PyValue::List(items)) => items.iter().filter_map(PyValue::code_points).collect(),
            _ => Vec::new(),
        }
    }

    pub(in crate::session::settle) fn get(&self, key: &str) -> Option<&PyValue> {
        self.0.iter().find(|(name, _)| name == key).map(|(_, v)| v)
    }

    /// `state[key] = value`: a key that is there keeps its place.
    pub(in crate::session::settle) fn set(&mut self, key: &str, value: PyValue) {
        match self.0.iter_mut().find(|(name, _)| name == key) {
            Some((_, slot)) => *slot = value,
            None => self.0.push((key.to_owned(), value)),
        }
    }

    /// The judged stems (the list is checked at parse).
    pub(in crate::session::settle) fn judged(&self) -> Vec<&str> {
        match self.get("judged") {
            Some(PyValue::List(items)) => items.iter().filter_map(PyValue::as_text).collect(),
            _ => Vec::new(),
        }
    }

    /// The judged stems as the loaded handles spell them ([`PyValue::handle_text`]): a lone text that names no file
    /// is left out (it stays in the state).
    pub(in crate::session::settle) fn judged_handles(&self) -> Vec<String> {
        match self.get("judged") {
            Some(PyValue::List(items)) => items.iter().filter_map(PyValue::handle_text).collect(),
            _ => Vec::new(),
        }
    }

    /// `json.dumps(state)` (default separators, `ensure_ascii`), the bytes `jobs.write_json` writes.
    pub(in crate::session::settle) fn dumps(&self) -> String {
        PyValue::dumps_pairs(&self.0, Mode::AsciiSurrogateEscape)
    }
}

/// `sorted(texts)` by code points, each once.
pub(in crate::session::settle) fn sorted_unique(mut texts: Vec<String>) -> Vec<String> {
    texts.sort_by(|a, b| code_points(a).cmp(code_points(b)));
    texts.dedup();
    texts
}

/// [`sorted_unique`] of texts held as code points (a lone surrogate among them), as a list of texts.
pub(in crate::session::settle) fn sorted_unique_points(mut texts: Vec<Vec<u32>>) -> PyValue {
    texts.sort();
    texts.dedup();
    PyValue::List(texts.into_iter().map(PyValue::from_code_points).collect())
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
/// The refusals are the ones with fixed words: a JSON syntax error (`syntax::check` words it as `JSONDecodeError`
/// does), a JSON value that is no state.
pub(in crate::session::settle) fn bad_text(text: &str) -> Outcome {
    match syntax::check(text) {
        Check::Refused(why) => return cannot_be_read(&why),
        // a state nested past the bound is corrupt: refused, nothing is written
        Check::Beyond(TOO_DEEP) => {
            return cannot_be_read("it is nested deeper than this port reads");
        }
        Check::Beyond(why) => return Outcome::unported(why),
        Check::Valid => {}
    }
    match build(text) {
        Ok(state @ PyValue::Dict(_)) if matches!(state.get("judged"), Some(PyValue::List(_))) => {
            Outcome::unported("a settle state whose judged handles are not all texts")
        }
        Ok(_) => refusal(&format!(
            "{STATE_NAME} has no list of judged memories: nothing was changed; repair or remove it by hand"
        )),
        Err(Beyond(why)) => Outcome::unported(why),
    }
}

/// [`read_state`] for the commands that hold the state as read ([`State::parse_wide`]).
pub(in crate::session::settle) fn read_state_wide(folder: &Path) -> Result<Stored, Outcome> {
    let Some(text) = read_text(folder)? else {
        return Ok(Stored::FirstUse);
    };
    State::parse_wide(&text)
        .map(Stored::Existing)
        .map_err(|Unreadable| bad_text(&text))
}

pub(in crate::session::settle) fn read_state(folder: &Path) -> Result<Stored, Outcome> {
    let Some(text) = read_text(folder)? else {
        return Ok(Stored::FirstUse);
    };
    State::parse(&text)
        .map(Stored::Existing)
        .map_err(|Unreadable| bad_text(&text))
}
