//! Ranking notes for `mem search`: the BM25F corpus, `rank`, the cut-off, `term_idf`, `holders` and `linked_notes`
//! (`notes/search.py`). Scores replicate Python's float operations in the same order, so they compare equal.

mod links;
#[cfg(test)]
mod tests;

use super::Note;
use super::find::{Filters, Stop, matching_notes, title};
use super::show::get;
use crate::memories::tokenize;
use crate::py;
use crate::yaml::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

pub use links::link_targets;

const BM25_K1: f64 = 2.0;
/// Field order matters: Python sums the weighted frequencies in this order.
const FIELDS: usize = 2;
const FIELD_WEIGHTS: [f64; FIELDS] = [8.0, 1.0];
const FIELD_B: [f64; FIELDS] = [0.3, 0.75];

/// `mem search` hides notes scoring under this share of the top note's score.
pub const CUTOFF: f64 = 0.5;
/// How many printed results seed `linked_notes`, and how many linked notes it returns.
const LINK_SEEDS: usize = 10;
const LINK_EXTRA: usize = 10;

type Counts = HashMap<String, usize>;

/// Searchable text per field: the title (`claim` for knowledge notes), and the body with topics and authors.
fn fields(note: &Note) -> [String; FIELDS] {
    let mut parts: Vec<String> = ["topics", "authors"]
        .iter()
        .filter_map(|key| match get(&note.meta, key) {
            Some(Value::List(items)) => {
                Some(items.iter().map(py::str_of).collect::<Vec<_>>().join(" "))
            }
            _ => None,
        })
        .collect();
    parts.push(note.body.clone());
    [title(note), parts.join("\n")]
}

/// Notes with per-field term counts and lengths, so many queries can be ranked without re-reading notes.
#[derive(Debug)]
pub struct Corpus {
    pub notes: Vec<Note>,
    counts: Vec<[Counts; FIELDS]>,
    lengths: Vec<[usize; FIELDS]>,
    average: [f64; FIELDS],
}

/// A note with its score.
#[derive(Debug, Clone, Copy)]
pub struct Hit<'a> {
    pub note: &'a Note,
    pub score: f64,
}

fn count_terms(text: &str) -> Counts {
    let mut counts = Counts::new();
    for token in tokenize(text) {
        *counts.entry(token).or_insert(0) += 1;
    }
    counts
}

impl Corpus {
    /// Reads and tokenizes the notes matching `filters` once; the second value holds the skip warnings.
    ///
    /// # Errors
    /// [`Stop`], as [`matching_notes`].
    pub fn build(root: &Path, filters: &Filters) -> Result<(Self, Vec<String>), Stop> {
        let matched = matching_notes(root, filters)?;
        Ok((Self::from_notes(matched.notes), matched.warnings))
    }

    #[must_use]
    pub fn from_notes(notes: Vec<Note>) -> Self {
        let counts: Vec<[Counts; FIELDS]> = notes
            .iter()
            .map(|note| fields(note).map(|text| count_terms(&text)))
            .collect();
        let lengths: Vec<[usize; FIELDS]> = counts
            .iter()
            .map(|fields| fields.each_ref().map(|c| c.values().sum()))
            .collect();
        let total = notes.len();
        #[expect(
            clippy::cast_precision_loss,
            reason = "token counts stay far below 2^53, so the division is Python's int / int"
        )]
        let average = std::array::from_fn(|f| {
            if total == 0 {
                0.0
            } else {
                lengths.iter().map(|l| l[f]).sum::<usize>() as f64 / total as f64
            }
        });
        Self {
            notes,
            counts,
            lengths,
            average,
        }
    }

    fn holds(&self, index: usize, term: &str) -> bool {
        self.counts[index].iter().any(|c| c.contains_key(term))
    }

    /// BM25 IDF of each term, where a note counts when the term is in any of its fields.
    #[must_use]
    pub fn term_idf<S: AsRef<str>>(&self, terms: &[S]) -> BTreeMap<String, f64> {
        let total = self.notes.len();
        terms
            .iter()
            .map(|term| {
                let term = term.as_ref();
                let n = (0..total).filter(|i| self.holds(*i, term)).count();
                (term.to_owned(), idf(total, n))
            })
            .collect()
    }

    /// The best BM25F matches, best first, ties by path; notes scoring 0 are omitted.
    #[must_use]
    pub fn rank(&self, query: &str, limit: usize) -> Vec<Hit<'_>> {
        let mut terms: Vec<String> = Vec::new();
        for token in tokenize(query) {
            if !terms.contains(&token) {
                terms.push(token);
            }
        }
        let idf = self.term_idf(&terms);
        let mut scored: Vec<Hit> = Vec::new();
        for (index, note) in self.notes.iter().enumerate() {
            let mut score = 0.0_f64;
            for term in &terms {
                let tf = self.weighted_frequency(index, term);
                if tf != 0.0 {
                    score += idf[term] * tf * (BM25_K1 + 1.0) / (tf + BM25_K1);
                }
            }
            if score > 0.0 {
                scored.push(Hit { note, score });
            }
        }
        scored.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.note.rel.cmp(&b.note.rel))
        });
        scored.truncate(limit);
        scored
    }

    /// The length-normalized term frequency summed over the fields, in field order.
    fn weighted_frequency(&self, index: usize, term: &str) -> f64 {
        let mut tf = 0.0_f64;
        for f in 0..FIELDS {
            let count = self.counts[index][f].get(term).copied().unwrap_or(0);
            if count > 0 && self.average[f] != 0.0 {
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "counts and lengths stay far below 2^53"
                )]
                let (count, length) = (count as f64, self.lengths[index][f] as f64);
                tf += FIELD_WEIGHTS[f] * count
                    / (1.0 - FIELD_B[f] + FIELD_B[f] * length / self.average[f]);
            }
        }
        tf
    }

    /// The notes that hold each term in any field (an empty list: no note holds it).
    #[must_use]
    pub fn holders<S: AsRef<str>>(&self, terms: &[S]) -> BTreeMap<String, Vec<&Note>> {
        terms
            .iter()
            .map(|term| {
                let term = term.as_ref();
                let found = (0..self.notes.len())
                    .filter(|i| self.holds(*i, term))
                    .map(|i| &self.notes[i])
                    .collect();
                (term.to_owned(), found)
            })
            .collect()
    }

    /// Up to ten notes linked to or from the first ten printed results of `ranked` (the full ranking), not among its
    /// first `shown` nor in `exclude`, as (note, own score; 0 when it does not match the query). Order: the scores of
    /// the seeds a note is linked with, summed, plus its own score, ties by path.
    #[must_use]
    pub fn linked_notes<'a>(
        &'a self,
        root: &Path,
        ranked: &[Hit<'_>],
        shown: usize,
        exclude: &HashSet<&str>,
    ) -> Vec<(&'a Note, f64)> {
        let by_rel: HashMap<&str, &Note> = self.notes.iter().map(|n| (n.rel.as_str(), n)).collect();
        let mut graph: HashMap<&str, BTreeSet<&str>> =
            by_rel.keys().map(|rel| (*rel, BTreeSet::new())).collect();
        for note in &self.notes {
            for target in link_targets(root, note) {
                if let Some((target, _)) = by_rel.get_key_value(target.as_str())
                    && *target != note.rel
                {
                    graph.entry(note.rel.as_str()).or_default().insert(target);
                    graph.entry(target).or_default().insert(note.rel.as_str());
                }
            }
        }
        let own: HashMap<&str, f64> = ranked
            .iter()
            .map(|h| (h.note.rel.as_str(), h.score))
            .collect();
        let printed: HashSet<&str> = ranked
            .iter()
            .take(shown)
            .map(|h| h.note.rel.as_str())
            .collect();
        let mut support: HashMap<&str, f64> = HashMap::new();
        for hit in ranked.iter().take(shown.min(LINK_SEEDS)) {
            for rel in &graph[hit.note.rel.as_str()] {
                if !printed.contains(rel) && !exclude.contains(rel) {
                    *support.entry(rel).or_insert(0.0) += hit.score;
                }
            }
        }
        let total = |rel: &str| support[rel] + own.get(rel).copied().unwrap_or(0.0);
        let mut best: Vec<&str> = support.keys().copied().collect();
        best.sort_by(|a, b| total(b).total_cmp(&total(a)).then_with(|| a.cmp(b)));
        best.truncate(LINK_EXTRA);
        best.into_iter()
            .map(|rel| (by_rel[rel], own.get(rel).copied().unwrap_or(0.0)))
            .collect()
    }
}

fn idf(total: usize, holding: usize) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "note counts stay far below 2^53"
    )]
    let (total, holding) = (total as f64, holding as f64);
    (1.0 + (total - holding + 0.5) / (holding + 0.5)).ln()
}

/// `(kept, hidden)`: `ranked` (best first) split at [`CUTOFF`] of the top score.
#[must_use]
pub fn split_by_cutoff<'r, 'a>(ranked: &'r [Hit<'a>]) -> (&'r [Hit<'a>], &'r [Hit<'a>]) {
    let Some(top) = ranked.first() else {
        return (&[], &[]);
    };
    let floor = top.score * CUTOFF;
    ranked.split_at(ranked.iter().take_while(|h| h.score >= floor).count())
}
