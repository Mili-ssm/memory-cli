//! Memories: the record, its vocabularies and how the engine reads them (`memory_cli/memories/{model,parse}.py`).
//!
//! Reading is lenient: a bad optional value reads as absent, and a file that cannot be read or lacks a required
//! field becomes a record with `error` set, never a failure of the load. Writing is not ported yet.

mod load;
mod parse;
mod sightings;

pub use load::{load_memories, to_json};
pub use parse::parse_text;

use serde::Serialize;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub scope: &'static str,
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
}

impl Memory {
    /// The record of a file whose reading failed: the engine's `base` with `error` set.
    #[must_use]
    pub fn base(scope: Scope, handle: &str) -> Self {
        Self {
            scope: scope.name(),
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
        }
    }
}
