//! The memory record as data: its fields, the vocabularies of its fields and the one-line checks
//! (`memory_cli/memories/model.py`).

use crate::py::{PyError, line_count, strip};
use serde::Serialize;
use std::path::PathBuf;

mod short;

pub(crate) use short::short_problems;
pub(super) use short::{ascii_short_problems, short_refusal};

pub(in crate::memories) const SHORT_LIMIT: usize = 120;
pub(super) const TRIAGE_REASON_LIMIT: usize = 200;
const TOPIC_LIMIT: usize = 24;

pub const KINDS: [&str; 7] = [
    "decision",
    "constraint",
    "pitfall",
    "lesson",
    "finding",
    "document",
    "state",
];
pub const ORIGINS: [&str; 3] = ["web", "pipeline", "transcript"];
pub const REACHES: [&str; 2] = ["project", "general"];
pub const WEIGHTS: [&str; 3] = ["light", "medium", "strong"];
pub const STATUSES: [&str; 4] = ["active", "refuted", "superseded", "forgotten"];
pub const TRIAGES: [&str; 1] = ["pending"];
/// The only value of `valid_until_set`.
pub const MANUAL: &str = "manual";
/// A memory folder inside a repository, and the global folder inside the store.
pub const PROJECT_DIR: &str = ".memory";
pub const GLOBAL_DIR: &str = "memories";

/// Where a memory lives: it decides whether a symlink is followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Project,
    Global,
}

impl Scope {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Scope::Project => "project",
            Scope::Global => "global",
        }
    }
}

/// A memory as the engine reads it. Dates are ISO strings; `observed` is the decimal digits of a Python integer. A
/// record whose `error` is set holds the defaults below, whatever its file said.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Memory {
    pub scope: Scope,
    pub handle: String,
    pub kind: &'static str,
    pub claim: String,
    pub created: Option<String>,
    pub observed: String,
    pub status: &'static str,
    pub context: Option<String>,
    pub valid_until: Option<String>,
    pub sources: Vec<String>,
    pub body: String,
    pub error: Option<String>,
    pub last_observed: Option<String>,
    pub distinct_from: Vec<String>,
    pub promote: Option<&'static str>,
    pub refuted: Option<String>,
    pub superseded_by: Option<String>,
    pub origin: Option<&'static str>,
    pub reach: Option<&'static str>,
    pub weight: Option<&'static str>,
    pub owner_confirmed: Option<String>,
    pub triage: Option<&'static str>,
    pub triage_reason: Option<String>,
    pub released: Option<String>,
    pub general: Option<String>,
    pub short: Option<String>,
    pub short_by: Option<&'static str>,
    pub topic: Option<String>,
    pub load: Option<&'static str>,
    pub log: Vec<String>,
    pub versions: Vec<String>,
    pub reviewed: Option<String>,
    pub reworded: Option<String>,
    pub reword_failed: Option<String>,
    pub valid_until_set: Option<&'static str>,
    pub moved_to: Option<String>,
    pub moved_from: Option<String>,
    pub moved_on: Option<String>,
    /// `mark_repository` set it: a repository commits the file, so its owner confirmation is not the reader's.
    #[serde(skip)]
    pub from_repository: bool,
    /// The file the record was read from; not part of the record the tests compare.
    #[serde(skip)]
    pub path: Option<PathBuf>,
}

impl Memory {
    /// `is_live`: readable, active and not past its end date (`today` is an ISO date, which orders as text).
    #[must_use]
    pub fn is_live(&self, today: &str) -> bool {
        self.error.is_none()
            && self.status == "active"
            && self.valid_until.as_deref().is_none_or(|end| end >= today)
    }

    /// The record of a file that is not a memory: the base record with `error` set (`Memory.error` text).
    #[must_use]
    pub fn failed(scope: Scope, handle: &str, failure: &PyError) -> Self {
        let mut broken = Self::base(scope, handle);
        broken.error = Some(failure.text());
        broken
    }

    /// The record of a file whose reading failed: the engine's `base` with `error` set.
    #[must_use]
    pub fn base(scope: Scope, handle: &str) -> Self {
        Self {
            scope,
            handle: handle.to_owned(),
            kind: "lesson",
            claim: String::new(),
            created: None,
            observed: "1".into(),
            status: "active",
            context: None,
            valid_until: None,
            sources: Vec::new(),
            body: String::new(),
            error: None,
            last_observed: None,
            distinct_from: Vec::new(),
            promote: None,
            refuted: None,
            superseded_by: None,
            origin: None,
            reach: None,
            weight: None,
            owner_confirmed: None,
            triage: None,
            triage_reason: None,
            released: None,
            general: None,
            short: None,
            short_by: None,
            topic: None,
            load: None,
            log: Vec::new(),
            versions: Vec::new(),
            reviewed: None,
            reworded: None,
            reword_failed: None,
            valid_until_set: None,
            moved_to: None,
            moved_from: None,
            moved_on: None,
            from_repository: false,
            path: None,
        }
    }

    /// `mark_repository` for one record: it came from a repository, and the owner confirmation in the file goes.
    pub fn mark_repository(&mut self) {
        self.from_repository = true;
        self.owner_confirmed = None;
    }
}

/// Why `text` is not one non-blank line of at most `limit` characters with no outer whitespace.
enum LineFault {
    Empty,
    Spaces,
    Lines,
    Long(usize),
}

fn line_fault(text: &str, limit: usize) -> Option<LineFault> {
    if strip(text).is_empty() {
        Some(LineFault::Empty)
    } else if text != strip(text) {
        Some(LineFault::Spaces)
    } else if line_count(text) != 1 {
        Some(LineFault::Lines)
    } else {
        Some(text.chars().count())
            .filter(|length| *length > limit)
            .map(LineFault::Long)
    }
}

fn one_line(text: &str, limit: usize) -> bool {
    line_fault(text, limit).is_none()
}

/// What keeps `text` from being a short form, in words; `None` for a valid one.
pub(crate) fn short_fault(text: &str) -> Option<String> {
    Some(match line_fault(text, SHORT_LIMIT)? {
        LineFault::Empty => "short is empty".to_owned(),
        LineFault::Spaces => "short has spaces at its ends".to_owned(),
        LineFault::Lines => "short must be one line".to_owned(),
        LineFault::Long(length) => {
            format!("short has {length} characters, at most {SHORT_LIMIT}")
        }
    })
}

/// `valid_short`: one non-blank line of at most 120 characters with no outer whitespace.
#[must_use]
pub fn valid_short(text: &str) -> bool {
    one_line(text, SHORT_LIMIT)
}

/// `valid_triage_reason`: the same, up to 200 characters.
#[must_use]
pub fn valid_triage_reason(text: &str) -> bool {
    one_line(text, TRIAGE_REASON_LIMIT)
}

fn topic_word(word: &str) -> bool {
    let mut bytes = word.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `valid_topic`: one or two `[a-z0-9-]` words (starting with a letter or digit), at most 24 characters, not `other`.
#[must_use]
pub fn valid_topic(text: &str) -> bool {
    text.chars().count() <= TOPIC_LIMIT
        && text != "other"
        && match text.split_once(' ') {
            Some((first, second)) => topic_word(first) && topic_word(second),
            None => topic_word(text),
        }
}

#[cfg(test)]
mod tests {
    use super::{valid_short, valid_topic};

    #[test]
    fn one_line_checks() {
        assert!(valid_short("a b"));
        assert!(!valid_short(" a"));
        assert!(valid_topic("api design"));
        assert!(!valid_topic("other"));
        assert!(!valid_topic("-a"));
        assert!(!valid_topic("a b c"));
    }
}
