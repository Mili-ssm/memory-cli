//! How a memory hit prints in `mem search` (`commands/read.py::_memory_line`, `common._memory_status`,
//! `common._unconfirmed`): the one-line form, and the bare handle of the `paths` detail.
//!
//! A hit is never `quarantined`: the loader drops those. The `from repository` mark (a record git tracks in a parent
//! or child project) is the caller's to know (`tracked`) and arrives as an argument; it also takes the owner's
//! confirmation away, as Python's `mark_repository` does.

use super::hits::{Stage, stage};
use crate::memories::{Memory, quarantined, standing};
use crate::py::squash;

const FROM_REPOSITORY: &str = "from repository";

/// `_memory_status` with `named=True` and lifetimes: the label of a record that is not live (`cold, ended <day>`
/// for a cold one, `forgotten` for a record past `forget_after`).
pub(crate) fn status_label(
    memory: &Memory,
    today: &str,
    forget_after: Option<i64>,
) -> Option<String> {
    if memory.status != "active" {
        return Some(memory.status.to_owned());
    }
    let ended = memory.valid_until.as_deref().filter(|end| *end < today)?;
    Some(match stage(memory, today, forget_after) {
        Some(Stage::Cold) => format!("cold, ended {ended}"),
        _ => "forgotten".to_owned(),
    })
}

/// `status_label` with `ended` added to a forgotten active record (`_memory_line`).
fn dead_label(memory: &Memory, today: &str, forget_after: Option<i64>) -> Option<String> {
    let label = status_label(memory, today, forget_after)?;
    match memory.valid_until.as_deref() {
        Some(ended) if label == "forgotten" && memory.status == "active" => {
            Some(format!("forgotten, ended {ended}"))
        }
        _ => Some(label),
    }
}

/// `_unconfirmed`: a web finding is unchecked until a second source confirms it, a transcript memory until another
/// session shows it.
pub(crate) fn unconfirmed(memory: &Memory, repository: bool) -> &'static str {
    let unconfirmed_now = if repository {
        let mut unconfirmed = memory.clone();
        unconfirmed.owner_confirmed = None;
        standing(&unconfirmed)
    } else {
        standing(memory)
    };
    match memory.origin {
        Some("transcript") if unconfirmed_now == Some("unconfirmed") => {
            ", from transcript, unconfirmed"
        }
        Some("transcript") => ", from transcript",
        Some("web") => ", web, unconfirmed",
        _ => "",
    }
}

/// The whole `paths` line of a memory: `m:<handle>`, and the mark of a record from a repository.
#[must_use]
pub fn handle_line(memory: &Memory, repository: bool) -> String {
    if repository {
        format!("m:{}\t{FROM_REPOSITORY}", memory.handle)
    } else {
        format!("m:{}", memory.handle)
    }
}

/// `_memory_line`: the handle, the facts in brackets and the claim on one line, tab separated.
#[must_use]
pub fn memory_line(
    memory: &Memory,
    today: &str,
    forget_after: Option<i64>,
    repository: bool,
) -> String {
    let created = memory
        .created
        .as_deref()
        .map_or_else(|| "undated".to_owned(), |day| format!("created {day}"));
    let until = memory
        .valid_until
        .as_deref()
        .filter(|end| *end > today)
        .map_or_else(String::new, |end| format!(", until {end}"));
    let dead =
        dead_label(memory, today, forget_after).map_or_else(String::new, |d| format!(", {d}"));
    let claim = squash(&memory.claim);
    let quarantine = if quarantined(memory) {
        ", quarantine"
    } else {
        ""
    };
    format!(
        "m:{}\t[memory: {}, observed {}, {created}{until}{}{quarantine}{dead}{}]\t{claim}",
        memory.handle,
        memory.kind,
        memory.observed,
        unconfirmed(memory, repository),
        if repository {
            format!(", {FROM_REPOSITORY}")
        } else {
            String::new()
        },
    )
}
