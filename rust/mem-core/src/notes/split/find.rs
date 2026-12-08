//! `split_candidates.find_candidates`: the strict descendant topics that five live notes name on a part.

use crate::notes::meta::get;
use crate::notes::{Note, Topics};
use crate::yaml::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Notes needed on a topic before it is a candidate.
const MIN_NOTES: usize = 5;

/// A synthesis part as the search sees it.
pub(in crate::notes) struct Part<'a> {
    /// `<synthesis>#<section>`.
    pub name: String,
    /// The topics the synthesis declares.
    pub topics: &'a [String],
}

/// A part and a topic with the notes that move.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::notes) struct Candidate {
    pub part: String,
    pub topic: String,
    pub notes: Vec<String>,
}

/// `_attached_part`: the part a live knowledge note belongs to, and its topic list.
fn attached<'a>(note: &'a Note, parts: &[Part]) -> Option<(usize, &'a [Value])> {
    if note.kind != "knowledge" || note.error.is_some() {
        return None;
    }
    let Some(Value::Str(part)) = get(&note.meta, "part_of") else {
        return None;
    };
    if !matches!(get(&note.meta, "superseded_by"), None | Some(Value::Null)) {
        return None;
    }
    let Some(Value::List(tags)) = get(&note.meta, "topics") else {
        return None;
    };
    // `parts` is a dict in Python: a repeated name keeps the last.
    let at = parts.iter().rposition(|p| &p.name == part)?;
    Some((at, tags))
}

pub(in crate::notes) fn find(notes: &[Note], parts: &[Part], known: &Topics) -> Vec<Candidate> {
    let mut groups: BTreeMap<(&str, &str), BTreeSet<&str>> = BTreeMap::new();
    for note in notes {
        let Some((at, tags)) = attached(note, parts) else {
            continue;
        };
        let part = &parts[at];
        for tag in tags {
            let Value::Str(topic) = tag else { continue };
            let ancestors = known.ancestors(topic);
            if known.contains(topic)
                && !part.topics.contains(topic)
                && part.topics.iter().any(|t| ancestors.contains(&t.as_str()))
            {
                groups
                    .entry((part.name.as_str(), topic.as_str()))
                    .or_default()
                    .insert(note.rel.as_str());
            }
        }
    }
    groups
        .into_iter()
        .filter(|(_, paths)| paths.len() >= MIN_NOTES)
        .map(|((part, topic), paths)| Candidate {
            part: part.to_owned(),
            topic: topic.to_owned(),
            notes: paths.into_iter().map(str::to_owned).collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
