//! `mem related`: the notes a note links to, the notes linking to it and its most similar notes, and the notes that
//! name it without linking (`notes/search.py` `related` and `unlinked_mentions`).

mod mention;
#[cfg(test)]
mod tests;

use super::Note;
use super::meta::title;
use super::search::{Corpus, link_targets};
use std::collections::HashSet;
use std::path::Path;

pub use mention::{MentionUnsupported, unlinked_mentions};

/// The title `related` ranks by (`claim` for a knowledge note).
#[must_use]
pub fn title_of(note: &Note) -> String {
    title(note)
}

/// The three lists of `related`, each as the notes in print order.
#[derive(Debug)]
pub struct Related<'a> {
    pub links_to: Vec<&'a Note>,
    pub linked_from: Vec<&'a Note>,
    pub similar: Vec<&'a Note>,
}

/// Notes `rel` links to, notes linking to it (typed notes only, by path) and its `limit` most similar notes;
/// `None` when `rel` is not a note of `corpus`.
#[must_use]
pub fn related<'a>(
    root: &Path,
    corpus: &'a Corpus,
    rel: &str,
    limit: usize,
) -> Option<Related<'a>> {
    let note = corpus.notes.iter().find(|n| n.rel == rel)?;
    let outgoing = link_targets(root, note);
    let mut links_to: Vec<&Note> = corpus
        .notes
        .iter()
        .filter(|n| outgoing.contains(&n.rel) && n.rel != rel)
        .collect();
    let mut linked_from: Vec<&Note> = corpus
        .notes
        .iter()
        .filter(|n| n.rel != rel && link_targets(root, n).contains(rel))
        .collect();
    let mut seen: HashSet<&str> = HashSet::from([rel]);
    seen.extend(links_to.iter().chain(&linked_from).map(|n| n.rel.as_str()));
    let similar = corpus
        .rank(&title(note), limit + seen.len())
        .into_iter()
        .map(|hit| hit.note)
        .filter(|n| !seen.contains(n.rel.as_str()))
        .take(limit)
        .collect();
    links_to.sort_by(|a, b| a.rel.cmp(&b.rel));
    linked_from.sort_by(|a, b| a.rel.cmp(&b.rel));
    Some(Related {
        links_to,
        linked_from,
        similar,
    })
}
