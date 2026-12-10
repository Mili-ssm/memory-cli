//! The syntheses a `--deep` search lists (`syntheses/edit.py::match_sections`, over `document.load`).

use super::verdict::{Loaded, is_summary, load};
use crate::memories::{is_stopword, tokenize};
use crate::notes::Stop;
use crate::py;
use std::collections::HashSet;
use std::path::Path;

/// Sections shown per query.
const LIMIT: usize = 2;

/// A section a query matched: `s:<handle>#<section>` and its line `<title>: <heading>`.
#[derive(Debug, PartialEq, Eq)]
pub struct SectionHit {
    pub handle: String,
    pub section: String,
    pub title: String,
    pub heading: String,
}

/// The syntheses of a store, read once per command.
pub struct Library(Vec<Loaded>);

impl Library {
    /// `document.load(root / "syntheses")`.
    ///
    /// # Errors
    /// [`Stop::Unsupported`] for a file that does not load cleanly or that this port reads differently.
    pub fn load(root: &Path) -> Result<Self, Stop> {
        load(root).map(Self)
    }

    /// The syntheses, and the parts of them all: every section but the summary (`_stats_note_lines`).
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        let parts = self
            .0
            .iter()
            .flat_map(|synthesis| &synthesis.sections)
            .filter(|section| !is_summary(&section.handle))
            .count();
        (self.0.len(), parts)
    }

    /// Sections holding at least half (rounded up) of the query's non-stop-word terms in heading and first
    /// paragraph; best first: most terms in the heading, then most overall, then handle and line.
    #[must_use]
    pub fn matching(&self, query_tokens: &[String]) -> Vec<SectionHit> {
        let terms: HashSet<&str> = query_tokens
            .iter()
            .map(String::as_str)
            .filter(|t| !is_stopword(t))
            .collect();
        if terms.is_empty() {
            return Vec::new();
        }
        let need = terms.len().div_ceil(2);
        let held = |text: &str| -> usize {
            let tokens = tokenize(text);
            terms
                .iter()
                .filter(|t| tokens.iter().any(|k| k == *t))
                .count()
        };
        let mut scored = Vec::new();
        for synthesis in &self.0 {
            for section in &synthesis.sections {
                let overall = held(&format!(
                    "{} {}",
                    section.heading,
                    first_paragraph(&section.text)
                ));
                if overall >= need {
                    let in_heading = held(&section.heading);
                    scored.push((synthesis, section, in_heading, overall));
                }
            }
        }
        scored.sort_by(|a, b| {
            (b.2, b.3, &a.0.handle, a.1.line).cmp(&(a.2, a.3, &b.0.handle, b.1.line))
        });
        scored
            .into_iter()
            .take(LIMIT)
            .map(|(synthesis, section, ..)| SectionHit {
                handle: synthesis.handle.clone(),
                section: section.handle.clone(),
                title: synthesis.title.clone(),
                heading: section.heading.clone(),
            })
            .collect()
    }
}

/// `units.first_paragraph`: the text up to the first blank line (`\n\s*\n`); empty when that is the `Sources:` line.
fn first_paragraph(text: &str) -> &str {
    let text = py::strip(text);
    let blank_after = |at: usize| -> bool {
        text[at + 1..]
            .chars()
            .take_while(|c| py::is_space(*c))
            .any(|c| c == '\n')
    };
    let end = text
        .match_indices('\n')
        .map(|(at, _)| at)
        .find(|at| blank_after(*at))
        .unwrap_or(text.len());
    let paragraph = &text[..end];
    if paragraph.starts_with("Sources:") {
        ""
    } else {
        paragraph
    }
}

#[cfg(test)]
mod tests;
