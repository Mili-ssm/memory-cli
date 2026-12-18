//! What may go to the web (`web_input`, `question_problem`): the secret and forbidden-term checks of `mem remember`,
//! applied to the question and to each note claim. Anything the checks cannot judge is refused.

use super::items::Item;
use crate::memories::scan::{ListError, Term, secret_in, term_hits};
use crate::py;
use crate::py::json::value::PyValue;

/// The forbidden-terms list as `memories::scan::read_terms` answers it; the caller reads it once per run.
pub type Terms<'a> = Result<&'a [Term], ListError>;

/// A note that does not go to the web, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    pub handle: String,
    pub reason: String,
}

/// `WebInput`: the question and the claims that may go, and the notes that may not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebInput {
    pub items: Vec<Item>,
    pub dropped: Vec<Dropped>,
}

/// Why a text may not go to the web.
enum Cause {
    Secret(&'static str),
    ListUnreadable,
    Forbidden,
    /// Stricter than Python: a character the Unicode tables of this build and Python 3.12's may fold differently, or
    /// a list that cannot even be looked up.
    Unjudged(&'static str),
}

/// The secret check, then the forbidden-terms check with the soft terms of kind `note` counting as hits too (nobody
/// can approve them here).
fn screen(text: &str, terms: Terms<'_>) -> Option<Cause> {
    if let Some(name) = secret_in(&[text]) {
        return Some(Cause::Secret(name));
    }
    let terms = match terms {
        Ok(terms) => terms,
        Err(ListError::Unreadable) => return Some(Cause::ListUnreadable),
        Err(ListError::Uncertain(why)) => return Some(Cause::Unjudged(why.0)),
    };
    match term_hits(&[text], terms, Some("note")) {
        Ok(hits) if hits.is_empty() => None,
        Ok(_) => Some(Cause::Forbidden),
        Err(why) => Some(Cause::Unjudged(why.0)),
    }
}

fn note_reason(cause: &Cause) -> String {
    match cause {
        Cause::Secret(name) => format!("looks like a secret ({name})"),
        Cause::ListUnreadable => "forbidden-terms list unreadable".to_owned(),
        Cause::Forbidden => "contains a forbidden term".to_owned(),
        Cause::Unjudged(why) => format!("cannot be checked here ({why})"),
    }
}

fn question_reason(cause: &Cause) -> String {
    match cause {
        Cause::Secret(name) => format!("the question looks like a secret ({name})"),
        Cause::ListUnreadable => "forbidden-terms list unreadable".to_owned(),
        Cause::Forbidden => "the question contains a forbidden term".to_owned(),
        Cause::Unjudged(why) => format!("the question cannot be checked here ({why})"),
    }
}

fn text_of<'a>(note: &'a PyValue, key: &str) -> Option<&'a str> {
    note.get(key).and_then(PyValue::as_text)
}

/// `_shaped`: (handle, claim) of a note that has both as text, a handle that is not empty and a claim with more
/// than white space.
fn shaped(note: &PyValue) -> Option<(&str, &str)> {
    let handle = text_of(note, "handle").filter(|h| !h.is_empty())?;
    let claim = text_of(note, "claim").filter(|c| !py::strip(c).is_empty())?;
    Some((handle, claim))
}

/// `_label`: the handle of a note, `?` when it has none as text.
fn label(note: &PyValue) -> String {
    text_of(note, "handle").unwrap_or("?").to_owned()
}

/// `_web_problem`: why a well-shaped note may not go to the web (`claim` is its squashed claim).
fn web_problem(note: &PyValue, claim: &str, terms: Terms<'_>) -> Option<String> {
    if note
        .get("scope")
        .is_some_and(|scope| scope.as_text() != Some("global"))
    {
        return Some("not a global record".to_owned());
    }
    screen(claim, terms).map(|cause| note_reason(&cause))
}

/// `web_input`: the question as given, and each note claim that passes the checks. A note is a JSON object with
/// `handle` and `claim` and, when given, `"scope": "global"`: a project-scope record is never accepted, and a note
/// that is no object or lacks either text is dropped as `bad shape`.
#[must_use]
pub fn web_input(question: &str, notes: &[PyValue], terms: Terms<'_>) -> WebInput {
    let mut items = vec![Item::Question {
        text: question.to_owned(),
    }];
    let mut dropped = Vec::new();
    for note in notes {
        let Some((handle, claim)) = shaped(note) else {
            dropped.push(Dropped {
                handle: label(note),
                reason: "bad shape".to_owned(),
            });
            continue;
        };
        let claim = py::squash(claim);
        match web_problem(note, &claim, terms) {
            None => items.push(Item::Claim {
                handle: handle.to_owned(),
                text: claim,
            }),
            Some(reason) => dropped.push(Dropped {
                handle: handle.to_owned(),
                reason,
            }),
        }
    }
    WebInput { items, dropped }
}

/// `question_problem`: why the question may not go to the web, `None` when it may.
#[must_use]
pub fn question_problem(question: &str, terms: Terms<'_>) -> Option<String> {
    let text = py::squash(question);
    if text.is_empty() {
        return Some("the question is empty".to_owned());
    }
    screen(&text, terms).map(|cause| question_reason(&cause))
}
