//! Ranking notes for `mem search`: the BM25F corpus, `rank`, the cut-off, `term_idf`, `holders` and `linked_notes`
//! (`notes/search.py`). Scores replicate Python's float operations in the same order, so they compare equal.

pub(in crate::notes) mod links;
#[cfg(test)]
mod tests;

use super::Note;
use super::Stop;
use super::find::{Filters, matching_notes};
use super::meta::get;
use super::meta::title;
use crate::memories::tokenize;
use crate::yaml::Value;
use crate::yaml::python;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

pub(super) use links::exact_link_targets;
pub use links::link_targets;

const BM25_K1: f64 = 2.0;
/// The searchable fields: the title and the body (see [`fields`]).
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
            Some(Value::List(items)) => Some(
                items
                    .iter()
                    .map(python::str_of)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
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
    /// Term to the indexes of the notes holding it in any field, ascending.
    postings: HashMap<String, Vec<usize>>,
    /// Undirected link graph over note indexes, built by the first `linked_notes` call (for that call's root).
    graph: OnceLock<Vec<BTreeSet<usize>>>,
}

/// A note with its score.
#[derive(Debug, Clone, Copy)]
pub struct Hit<'a> {
    pub note: &'a Note,
    pub score: f64,
    index: usize,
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
        let mut postings: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, fields) in counts.iter().enumerate() {
            let terms: BTreeSet<&String> = fields.iter().flat_map(HashMap::keys).collect();
            for term in terms {
                postings.entry(term.clone()).or_default().push(index);
            }
        }
        Self {
            notes,
            counts,
            lengths,
            average,
            postings,
            graph: OnceLock::new(),
        }
    }

    fn postings_of(&self, term: &str) -> &[usize] {
        self.postings.get(term).map_or(&[], Vec::as_slice)
    }

    fn link_graph(&self, root: &Path) -> &[BTreeSet<usize>] {
        self.graph.get_or_init(|| {
            let by_rel: HashMap<&str, usize> = self
                .notes
                .iter()
                .enumerate()
                .map(|(i, n)| (n.rel.as_str(), i))
                .collect();
            let mut graph = vec![BTreeSet::new(); self.notes.len()];
            for (from, note) in self.notes.iter().enumerate() {
                for target in link_targets(root, note) {
                    if let Some(&to) = by_rel.get(target.as_str())
                        && to != from
                    {
                        graph[from].insert(to);
                        graph[to].insert(from);
                    }
                }
            }
            graph
        })
    }

    /// BM25 IDF of each term, where a note counts when the term is in any of its fields.
    #[must_use]
    pub fn term_idf<S: AsRef<str>>(&self, terms: &[S]) -> BTreeMap<String, f64> {
        let total = self.notes.len();
        terms
            .iter()
            .map(|term| {
                let term = term.as_ref();
                (term.to_owned(), idf(total, self.postings_of(term).len()))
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
        let candidates: BTreeSet<usize> = terms
            .iter()
            .flat_map(|term| self.postings_of(term).iter().copied())
            .collect();
        let mut scored: Vec<Hit> = Vec::new();
        for index in candidates {
            let note = &self.notes[index];
            let mut score = 0.0_f64;
            for term in &terms {
                let tf = self.weighted_frequency(index, term);
                if tf != 0.0 {
                    score += idf[term] * tf * (BM25_K1 + 1.0) / (tf + BM25_K1);
                }
            }
            if score > 0.0 {
                scored.push(Hit { note, score, index });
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

    /// The length-normalized term frequency summed over the fields, in field order: Python adds the weighted
    /// frequencies in that order, so the sum is not reorderable (float addition).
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
                let found = self
                    .postings_of(term)
                    .iter()
                    .map(|&i| &self.notes[i])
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
        let graph = self.link_graph(root);
        let own: HashMap<usize, f64> = ranked.iter().map(|h| (h.index, h.score)).collect();
        let printed: HashSet<usize> = ranked.iter().take(shown).map(|h| h.index).collect();
        let mut support: HashMap<usize, f64> = HashMap::new();
        for hit in ranked.iter().take(shown.min(LINK_SEEDS)) {
            for &linked in &graph[hit.index] {
                if !printed.contains(&linked) && !exclude.contains(self.notes[linked].rel.as_str())
                {
                    *support.entry(linked).or_insert(0.0) += hit.score;
                }
            }
        }
        let rel = |i: usize| self.notes[i].rel.as_str();
        let total = |i: usize| support[&i] + own.get(&i).copied().unwrap_or(0.0);
        let mut best: Vec<usize> = support.keys().copied().collect();
        best.sort_by(|&a, &b| {
            total(b)
                .total_cmp(&total(a))
                .then_with(|| rel(a).cmp(rel(b)))
        });
        best.truncate(LINK_EXTRA);
        best.into_iter()
            .map(|i| (&self.notes[i], own.get(&i).copied().unwrap_or(0.0)))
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
