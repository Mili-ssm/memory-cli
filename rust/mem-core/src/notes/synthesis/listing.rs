//! `mem synthesis list [--topic ID]` (`commands/synthesis.py` `_synthesis_list`): one line per synthesis.
//!
//! Native when this port reads every file of the folder as Python does (`verdict::entries`): a file Python loads
//! with an error gets its `skipped` line on standard error, with the path as pathlib prints it. A store with a file
//! this port reads differently (a YAML error it cannot word, a byte order mark, a heading whose handle the Pythons
//! disagree on) goes to Python, before anything is printed. Nothing is written.

use super::verdict::{Entry, Loaded, entries, is_summary};
use crate::memories::{Outcome, done};
use crate::notes::topics::Topics;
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

/// `--topic` and its descendants (only itself when `topics.yaml` cannot be used, with the line that says so);
/// `None` for no filter.
fn wanted(root: &Path, topic: Option<&str>) -> (Option<HashSet<String>>, String) {
    let Some(topic) = topic.filter(|topic| !topic.is_empty()) else {
        return (None, String::new());
    };
    let (known, warning) = Topics::load_or_warn(root);
    let ids = known.descendants(topic).into_iter().map(str::to_owned);
    (Some(ids.collect()), warning)
}

/// Runs `mem synthesis list`.
#[must_use]
pub fn list_syntheses(root: &Path, topic: Option<&str>) -> Outcome {
    let (wanted, mut err) = wanted(root, topic);
    // Python lists nothing for a folder it cannot read
    let listed = entries(root).unwrap_or_default();
    let mut out = String::new();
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
