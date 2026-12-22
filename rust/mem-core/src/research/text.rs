//! Page text against a quote: `normalize`, the one rule that decides whether a quote is on a page, and
//! `select_passages`, the paragraphs handed to the verdict step.
//!
//! Both rest on Unicode normalisation and case folding. A character that Python 3.12 (Unicode 15.0) and this
//! build's tables treat differently (`memories::scan`'s `vouched`) makes `normalize` fail and a paragraph with it
//! unselectable: stricter than Python for the few characters added to Unicode since, never more lenient.

use crate::memories::scan::{Uncertain, vouched};
use crate::memories::{token_set, tokenize, without_stopwords};
use crate::py;
use unicode_normalization::UnicodeNormalization;

/// A quote shorter than this, once normalized, is no quote.
pub const MIN_QUOTE: usize = 20;
/// A shorter paragraph is no passage.
pub const MIN_PARAGRAPH: usize = 20;
/// Passages handed to the verdict step, per page.
pub const PAGE_CHARS: usize = 3000;

/// `_PLAIN`: the typographic quotes and dashes that read as their ASCII form.
fn plain(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' | '\u{2032}' => '\'',
        '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' | '\u{2033}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        other => other,
    }
}

/// `normalize`: NFKC, typographic quotes and dashes made plain, runs of white space made one space.
///
/// # Errors
/// [`Uncertain`] for a character this build's Unicode tables may not normalise as Python 3.12 does.
pub fn normalize(text: &str) -> Result<String, Uncertain> {
    if !text.chars().all(vouched) {
        return Err(Uncertain(
            "a character added to Unicode after Python 3.12 may normalise differently",
        ));
    }
    let plain: String = text.nfkc().map(plain).collect();
    Ok(py::squash(&plain))
}

/// `re.split(r"\n\s*\n", page)`: the page cut at each line feed that ends, after only white space, in another one.
fn blank_line_chunks(page: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    let (mut start, mut from) = (0, 0);
    while let Some(found) = page[from..].find('\n') {
        let at = from + found;
        let after = &page[at + 1..];
        let run = &after[..after.find(|c| !py::is_space(c)).unwrap_or(after.len())];
        if let Some(last) = run.rfind('\n') {
            chunks.push(&page[start..at]);
            start = at + 1 + last + 1;
            from = start;
        } else {
            from = at + 1;
        }
    }
    chunks.push(&page[start..]);
    chunks
}

/// `_scored_paragraphs`: (score, index, paragraph) of each paragraph that shares a term and is long enough; the
/// paragraphs are blank-line separated, or line separated when the page has no blank line.
fn scored_paragraphs(page: &str, terms: &crate::memories::Tokens) -> Vec<(usize, usize, String)> {
    let mut chunks = blank_line_chunks(page);
    if chunks.len() == 1 {
        chunks = page.split('\n').collect();
    }
    let mut scored = Vec::new();
    for (index, chunk) in chunks.into_iter().enumerate() {
        let paragraph = py::squash(chunk);
        // a paragraph whose words Rust may split differently from Python is left out, never scored
        if !paragraph.chars().all(vouched) {
            continue;
        }
        let score = token_set(&paragraph).intersection(terms).count();
        if score > 0 && paragraph.chars().count() >= MIN_PARAGRAPH {
            scored.push((score, index, paragraph));
        }
    }
    scored
}

/// `select_passages`: whole paragraphs of `page` that share content words with `text`, best first, about `limit`
/// characters at most (one paragraph longer than that is cut). Empty when `text` itself holds a character the
/// tokenizer may read differently from Python's.
#[must_use]
pub fn select_passages(page: &str, text: &str, limit: usize) -> Vec<String> {
    if limit < MIN_QUOTE || !text.chars().all(vouched) {
        return Vec::new();
    }
    let terms = without_stopwords(&tokenize(text));
    let mut scored = scored_paragraphs(page, &terms);
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let (mut chosen, mut used) = (Vec::new(), 0);
    for (_, _, paragraph) in scored {
        let cut: String = paragraph.chars().take(limit).collect();
        let size = cut.chars().count();
        if used + size > limit {
            continue;
        }
        used += size;
        chosen.push(cut);
    }
    chosen
}
