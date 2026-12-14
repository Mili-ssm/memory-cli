//! `mem synthesis list [--topic ID]` (`commands/synthesis.py` `_synthesis_list`): one line per synthesis.
//!
//! Native when this port reads every file of the folder as Python does (`verdict::entries`): a file Python loads
//! with an error gets its `skipped` line on standard error, with the path as pathlib prints it. A store with a file
//! this port reads differently (a YAML error it cannot word, a byte order mark, a heading whose handle the Pythons
//! disagree on) goes to Python, before anything is printed. Nothing is written.

use super::verdict::{Entry, Loaded, entries, is_summary};
use crate::memories::{Outcome, defer_unported, done};
use crate::notes::topics::{Topics, TopicsError};
use std::collections::HashSet;
use std::fmt::Write as _;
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
    let Ok(listed) = entries(root) else {
        return Outcome::unported("a synthesis Python reads differently");
    };
    let (mut out, mut err) = (String::new(), String::new());
    for entry in &listed {
        match entry {
            Entry::Broken { path, error, .. } => {
                let _ = writeln!(err, "mem: skipped {path}: {error}");
            }
            Entry::Loaded(synthesis)
                if wanted
                    .as_ref()
                    .is_none_or(|ids| synthesis.topics.iter().any(|t| ids.contains(t))) =>
            {
                out.push_str(&line(synthesis));
            }
            Entry::Loaded(_) => {}
        }
    }
    done(out, err, 0)
}

#[cfg(test)]
mod tests;
