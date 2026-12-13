//! `mem synthesis list [--topic ID]` (`commands/synthesis.py` `_synthesis_list`): one line per synthesis.
//!
//! Native when every file of the folder loads and this port reads it as Python does (`verdict::load`); a store
//! with a file Python loads with an error (it words a `skipped` line on standard error with the path it was given)
//! or that this port reads differently goes to Python, before anything is printed. Nothing is written.

use super::verdict::{Loaded, is_summary, load};
use crate::memories::{Outcome, defer_unported, done};
use crate::notes::topics::{Topics, TopicsError};
use std::collections::HashSet;
use std::path::Path;

/// `s:HANDLE\tN parts, updated DAY\tTITLE`.
fn line(synthesis: &Loaded) -> String {
    let parts = synthesis
        .sections
        .iter()
        .filter(|section| !is_summary(&section.handle))
        .count();
    format!(
        "s:{}\t{parts} parts, updated {}\t{}\n",
        synthesis.handle, synthesis.updated, synthesis.title
    )
}

/// `--topic` and its descendants (`note_files.descendants` over the topic tree, empty when `topics.yaml` is
/// refused with a message); `None` for no filter, `Err` for a tree this port reads differently.
fn wanted(root: &Path, topic: Option<&str>) -> Result<Option<HashSet<String>>, Outcome> {
    let Some(topic) = topic.filter(|topic| !topic.is_empty()) else {
        return Ok(None);
    };
    match Topics::load(root) {
        Ok(known) => Ok(Some(
            known
                .descendants(topic)
                .into_iter()
                .map(str::to_owned)
                .collect(),
        )),
        Err(TopicsError::Message(_)) => Ok(Some(HashSet::from([topic.to_owned()]))),
        Err(TopicsError::Unsupported) => defer_unported("topics Python words itself"),
    }
}

/// Runs `mem synthesis list`: the lines, or the hand-over for a store this port reads differently.
#[must_use]
pub fn list_syntheses(root: &Path, topic: Option<&str>) -> Outcome {
    let wanted = match wanted(root, topic) {
        Ok(wanted) => wanted,
        Err(outcome) => return outcome,
    };
    let Ok(listed) = load(root) else {
        return Outcome::unported("a synthesis Python reads differently or skips");
    };
    let out = listed
        .iter()
        .filter(|synthesis| {
            wanted
                .as_ref()
                .is_none_or(|ids| synthesis.topics.iter().any(|t| ids.contains(t)))
        })
        .map(line)
        .collect();
    done(out, String::new(), 0)
}

#[cfg(test)]
mod tests;
