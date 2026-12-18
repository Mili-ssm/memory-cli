//! What may go to the web (`web_input`, `question_problem`): the secret and forbidden-term checks of `mem remember`,
//! applied to the question and to each note claim, and stricter, because this text leaves the machine (see
//! [`matching`] and [`secrets`]). Anything the checks cannot judge is refused.
//!
//! The types keep the driver honest: the text that may go out is a [`Cleared`] that only this module builds, the
//! terms come from [`load_terms`] alone, and a list that cannot be read refuses everything.

mod matching;
mod secrets;
mod terms;
#[cfg(test)]
mod tests;

use super::items::Item;
use crate::py;
use matching::{egress_match, unescaped};
use secrets::egress_secret;
pub use terms::{ListState, Terms, load_terms};

/// Text that passed the gate and may go to the web. Only this module makes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleared(String);

impl Cleared {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Something the driver must tell the owner: the gate let text through on less than a full check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// There is no forbidden term (no list, or none in it), so only the secret patterns were checked.
    NoTermsList,
}

impl Notice {
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Notice::NoTermsList => {
                "no forbidden terms (no list, or none in it): the text was checked for secrets only, not for terms"
            }
        }
    }
}

fn notice(terms: &Terms) -> Option<Notice> {
    terms
        .list()
        .is_some_and(<[_]>::is_empty)
        .then_some(Notice::NoTermsList)
}

/// A question that may go to the web.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Question {
    pub text: Cleared,
    pub notice: Option<Notice>,
}

/// Whether a note is of the global scope; anything else never goes to the web.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Global,
    NotGlobal,
}

impl Scope {
    /// The scope as a note record writes it.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        if text == "global" {
            Scope::Global
        } else {
            Scope::NotGlobal
        }
    }
}

/// Where a note comes from; the owner's own experiments (`experience`) go to the web only when the owner named the
/// note (`--contrast`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Experience,
    Other,
}

impl Origin {
    /// The origin as a note record writes it.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        if text == "experience" {
            Origin::Experience
        } else {
            Origin::Other
        }
    }
}

/// Who chose a note for the web: the owner named it (`--contrast`), or the memory step picked it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chosen {
    ByOwner,
    ByMemoryStep,
}

/// A note offered to the web as a claim; every field is required, so a missing scope is the caller's to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub handle: String,
    pub claim: String,
    pub scope: Scope,
    pub origin: Origin,
    pub chosen: Chosen,
}

/// A note that does not go to the web, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    pub handle: String,
    pub reason: String,
}

/// `WebInput`: the question and the claims that may go, and the notes that may not.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct WebInput {
    pub(super) items: Vec<Item>,
    pub(super) dropped: Vec<Dropped>,
    pub(super) notice: Option<Notice>,
}

impl WebInput {
    /// The question, then the claims that may go.
    #[must_use]
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The notes that may not go, and why.
    #[must_use]
    pub fn dropped(&self) -> &[Dropped] {
        &self.dropped
    }

    #[must_use]
    pub fn notice(&self) -> Option<Notice> {
        self.notice
    }
}

/// Why a text may not go to the web.
enum Cause {
    Secret(&'static str),
    ListUnreadable,
    Forbidden,
    /// Stricter than Python: a character the Unicode tables of this build and Python 3.12's may fold differently.
    Unjudged(&'static str),
}

/// The secret check, then the forbidden-terms check, with a term of any kind counting (nobody can approve a soft
/// one here).
fn screen(text: &str, terms: &Terms) -> Option<Cause> {
    if let Some(name) = egress_secret(text).or_else(|| egress_secret(&unescaped(text))) {
        return Some(Cause::Secret(name));
    }
    let Some(list) = terms.list() else {
        return Some(Cause::ListUnreadable);
    };
    match egress_match(text, list) {
        Ok(false) => None,
        Ok(true) => Some(Cause::Forbidden),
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

/// `_shaped`: a note with a handle that is not empty and a claim with more than white space.
fn shaped(note: &Note) -> bool {
    !note.handle.is_empty() && !py::strip(&note.claim).is_empty()
}

/// `_web_problem`: why a well-shaped note may not go to the web (`claim` is its squashed claim).
fn web_problem(note: &Note, claim: &str, terms: &Terms) -> Option<String> {
    if note.scope != Scope::Global {
        return Some("not a global record".to_owned());
    }
    if note.origin == Origin::Experience && note.chosen == Chosen::ByMemoryStep {
        return Some("own experience: not sent to the web".to_owned());
    }
    screen(claim, terms).map(|cause| note_reason(&cause))
}

/// `web_input`: the cleared question, and each note claim that passes the checks. A project-scope note and a note of
/// the owner's own experience are never accepted; a note with no handle or a blank claim is dropped as `bad shape`.
pub fn web_input(question: &Cleared, notes: &[Note], terms: &Terms) -> WebInput {
    let mut items = vec![Item::Question {
        text: question.clone(),
    }];
    let mut dropped = Vec::new();
    for note in notes {
        if !shaped(note) {
            dropped.push(Dropped {
                handle: note.handle.clone(),
                reason: "bad shape".to_owned(),
            });
            continue;
        }
        let claim = py::squash(&note.claim);
        match web_problem(note, &claim, terms) {
            None => items.push(Item::Claim {
                handle: note.handle.clone(),
                text: Cleared(claim),
            }),
            Some(reason) => dropped.push(Dropped {
                handle: note.handle.clone(),
                reason,
            }),
        }
    }
    WebInput {
        items,
        dropped,
        notice: notice(terms),
    }
}

/// `question_problem`, as the constructor of the only question that may go out: the squashed question, or why it
/// may not (empty, a secret, a forbidden term, a list that cannot be read).
///
/// # Errors
/// The reason the question may not go to the web.
pub fn question_problem(question: &str, terms: &Terms) -> Result<Question, String> {
    let text = py::squash(question);
    if text.is_empty() {
        return Err("the question is empty".to_owned());
    }
    match screen(&text, terms) {
        Some(cause) => Err(question_reason(&cause)),
        None => Ok(Question {
            text: Cleared(text),
            notice: notice(terms),
        }),
    }
}
