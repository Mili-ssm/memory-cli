//! The automatic rewording of a loaded lesson that got worse: which lessons it takes (`reword_candidates`); in
//! `pass` the state file and the decisions of one run, in `session` the text exchanged with the models and what of it holds, in `state` what is remembered of a pass.

mod pass;
mod session;
mod state;

pub use pass::{
    RewordState, SheetRow, check_reasons, reword_fingerprint, reword_give_ups, reword_sheet,
    reword_still_open,
};

pub use session::{
    Proposal, Survivor, reword_blocks, reword_outcome, reword_survivors, same_text, validate_reword,
};
pub use state::{reword_key, reword_state_after};

use super::collect::path_order;
use super::{FillRecord, Item, ProjectMemories, fill_records};
use crate::memories::rules::{OVER, choose};
use crate::memories::{Memory, Scope, got_worse, tallies, version_list};
use crate::py::json::value::PyValue;
use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::Path;

/// Lessons one automatic rewording session is asked about.
pub const REWORD_CAP: usize = 5;
/// Refused proposals for one version before the step gives up on it.
pub const REWORD_ATTEMPTS: i128 = 2;

/// False when the version dated `last` (the present one) is the pass's own rewording or the one the owner kept.
#[must_use]
pub fn reword_open(m: &Memory, last: &str) -> bool {
    m.reworded.as_deref() != Some(last) && m.reviewed.as_deref().is_none_or(|on| on < last)
}

/// A record's place in one view: global or the view's own project, and its handle.
fn place(m: &Memory) -> (bool, String) {
    (m.scope == Scope::Global, m.handle.clone())
}

/// The records that load, or are left out only for the size limit, in the view of one project (`None`: of none).
fn loading(
    found: &[ProjectMemories],
    global: &[Memory],
    path: Option<&Path>,
    today: &str,
) -> HashSet<(bool, String)> {
    let mine: Vec<Memory> = found
        .iter()
        .find(|one| path.is_some_and(|path| path_order(&one.project.path, path).is_eq()))
        .map(|one| one.repository_free().cloned().collect())
        .unwrap_or_default();
    let choice = choose(&mine, global, today);
    let over = choice.left.iter().filter(|(_, why)| *why == OVER);
    choice
        .loaded
        .iter()
        .copied()
        .chain(over.map(|(m, _)| *m))
        .map(place)
        .collect()
}

/// Each lesson that loads in some project's view, once, in the order met.
fn loading_anywhere<'a>(
    found: &'a [ProjectMemories],
    global: &'a [Memory],
    today: &str,
) -> Vec<(String, FillRecord<'a>)> {
    let records = fill_records(found, global);
    let mut views: Vec<Option<&Path>> = found
        .iter()
        .map(|one| Some(one.project.path.as_path()))
        .collect();
    if views.is_empty() {
        views.push(None);
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for view in views {
        let taken = loading(found, global, view, today);
        for record in &records {
            let of_view = record
                .project
                .is_none_or(|p| view.is_some_and(|path| path_order(&p.path, path).is_eq()));
            if of_view && taken.contains(&place(record.memory)) {
                let key = reword_key(
                    record.project.map(|p| p.key.as_str()),
                    &record.memory.handle,
                );
                if seen.insert(key.clone()) {
                    out.push((key, record.clone()));
                }
            }
        }
    }
    out
}

fn skipped(m: &Memory, key: &str, state: &PyValue, every: bool) -> bool {
    let versions = version_list(m);
    let Some((last, _)) = versions.last() else {
        return true;
    };
    (!every && !got_worse(m))
        || !reword_open(m, last)
        || m.reword_failed.as_ref() == Some(last)
        || state::done_with(state, key, last)
}

/// The lessons the rewording may take: loading in some project's view (or left out only for the size limit), got
/// worse, and not the pass's own rewording, the version the owner kept, given up on or spent. Most failed on the
/// present version first; at most [`REWORD_CAP`]. With `every`, lessons that did not get worse are taken too, and
/// there is no cap.
#[must_use]
pub fn reword_candidates<'a>(
    found: &'a [ProjectMemories],
    global: &'a [Memory],
    today: &str,
    state: &PyValue,
    every: bool,
) -> Vec<Item<'a>> {
    let mut out: Vec<Item<'a>> = loading_anywhere(found, global, today)
        .into_iter()
        .filter(|(key, record)| !skipped(record.memory, key, state, every))
        .map(|(_, record)| (record.id, record.memory))
        .collect();
    out.sort_by_cached_key(|(id, m)| {
        let failed = tallies(m).last().map_or(0, |t| t.failed);
        (Reverse(failed), id.clone())
    });
    if !every {
        out.truncate(REWORD_CAP);
    }
    out
}
