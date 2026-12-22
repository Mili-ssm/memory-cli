//! The automatic short-form fill: the lessons it is asked about (`fill_records`, `fill_candidates`), the ones it
//! leaves to the owner (`fill_wont_write`), and in `session` the text exchanged with the models.

mod items;
mod session;
mod state;

pub use items::{
    DryItem, FillItem, Known, claim_unchanged, dry_items, dry_text, item_refusal, load_flag,
    parse_item, scope_name, user_wrote_short,
};
pub use state::{FILL_FAILURES, FillState, fill_fingerprint, screen_proposals};

pub(super) use session::KEPT_CHARS;
pub use session::{
    CheckItem, Filled, check_lines, fill_lines, fill_problem, validate_check, validate_fill,
};

use super::{Item, Project, ProjectMemories};
use crate::memories::rules::eligible;
use crate::memories::{
    Attempts, Fill, Memory, Unsupported, fill_key, projects, sessions, valid_short, valid_topic,
};
use std::cmp::Reverse;

/// Lessons one `fill` session is asked about.
pub const FILL_CAP: usize = 30;

#[derive(Debug, Clone)]
pub struct FillRecord<'a> {
    /// `p<n>:<handle>` for the n-th project, `g:<handle>` for a global record.
    pub id: String,
    pub project: Option<&'a Project>,
    pub memory: &'a Memory,
}

/// Every readable record, with the ids of `collect`.
#[must_use]
pub fn fill_records<'a>(found: &'a [ProjectMemories], global: &'a [Memory]) -> Vec<FillRecord<'a>> {
    let mut out = Vec::new();
    for (n, one) in found.iter().enumerate() {
        out.extend(one.repository_free().map(|memory| FillRecord {
            id: format!("p{}:{}", n + 1, memory.handle),
            project: Some(&one.project),
            memory,
        }));
    }
    out.extend(global.iter().map(|memory| FillRecord {
        id: format!("g:{}", memory.handle),
        project: None,
        memory,
    }));
    out.retain(|record| record.memory.error.is_none());
    out
}

/// Could load as a rule, is not awaiting triage, and lacks a valid short form or topic.
fn wanted(m: &Memory, today: &str) -> bool {
    eligible(m, today)
        && m.triage != Some("pending")
        && !(m.short.as_deref().is_some_and(valid_short)
            && m.topic.as_deref().is_some_and(valid_topic))
}

/// The automatic fill's view: a lesson it will not try.
fn left_alone(record: &FillRecord<'_>, attempts: &Attempts) -> Result<bool, Unsupported> {
    let m = record.memory;
    let key = fill_key(record.project.map(|p| p.key.as_str()), &m.handle);
    Ok(attempts.gave_up(&key, &m.claim)?
        || (record.project.is_some() && m.weight == Some("strong") && m.owner_confirmed.is_none())
        || m.short.as_deref().is_some_and(valid_short))
}

/// The lessons that could load as a rule and lack a valid short form or topic. The confirmed first, then the most
/// corroborated; at most `cap`. With `attempts`, the automatic fill's view: a lesson it gave up on, a strong project
/// lesson the owner has not confirmed, and a lesson with a valid short form (it may be one the owner read) leave
/// before the cap.
///
/// # Errors
/// [`Unsupported`] from the attempts entry of a lesson.
pub fn fill_candidates<'a>(
    found: &'a [ProjectMemories],
    global: &'a [Memory],
    today: &str,
    cap: usize,
    attempts: Option<&Attempts>,
) -> Result<Vec<Item<'a>>, Unsupported> {
    let mut kept = Vec::new();
    for record in fill_records(found, global) {
        if !wanted(record.memory, today) {
            continue;
        }
        if let Some(attempts) = attempts
            && left_alone(&record, attempts)?
        {
            continue;
        }
        kept.push((record.id, record.memory));
    }
    kept.sort_by_cached_key(|(id, m)| {
        (
            m.owner_confirmed.is_none(),
            Reverse(projects(m).len()),
            Reverse(sessions(m).len()),
            id.clone(),
        )
    });
    kept.truncate(cap);
    Ok(kept)
}

/// True when the automatic fill will not write a short form for this lesson, so only the owner can. `memory` is
/// marked by `mark_repository` where the repository tracks it; `project_key` is `None` for a global lesson.
///
/// # Errors
/// [`Unsupported`] from the attempts entry of the lesson.
pub fn fill_wont_write(
    memory: &Memory,
    project_key: Option<&str>,
    attempts: &Attempts,
    today: &str,
) -> Result<bool, Unsupported> {
    Fill {
        attempts,
        project_key,
        tracked: None,
    }
    .wont_write(memory, today)
}
