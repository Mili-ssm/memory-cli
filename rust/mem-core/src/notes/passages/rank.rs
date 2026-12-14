//! Windows of a text, scored by BM25 against a query (`commands/read.py` `passages`).

use crate::memories::tokenize;
use std::collections::HashMap;

const K1: f64 = 1.2;
const B: f64 = 0.75;
/// `K1 + 1`, written as Python's literal (the sum is not the same double).
const K1_PLUS_ONE: f64 = 2.2;

/// One window: its first and last word numbers (from 1) and its text.
#[derive(Debug, PartialEq, Eq)]
pub struct Window {
    pub first: usize,
    pub last: usize,
    pub text: String,
}

/// The word count of the text and the best windows in document order.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub total: usize,
    pub windows: Vec<Window>,
}

/// What Python's `str.split()` splits on: the Unicode white space, and the ASCII separators `\x1c`-`\x1f`.
fn is_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// Where each window starts: half a window apart, the last one reaching the end of the text.
fn starts(total: usize, words: usize) -> Vec<usize> {
    let step = (words / 2).max(1);
    let mut starts = Vec::new();
    let mut start = 0;
    while start < total.max(1) {
        starts.push(start);
        if start.saturating_add(words) >= total {
            break;
        }
        start = start.saturating_add(step);
    }
    starts
}

/// `sum()` of floats as `CPython` 3.12+ does it: Neumaier's compensated summation.
fn py_sum(items: impl Iterator<Item = f64>) -> f64 {
    let (mut total, mut compensation) = (0.0_f64, 0.0_f64);
    for x in items {
        let t = total + x;
        compensation += if total.abs() >= x.abs() {
            (total - t) + x
        } else {
            (x - t) + total
        };
        total = t;
    }
    if compensation != 0.0 && compensation.is_finite() {
        total += compensation;
    }
    total
}

/// Window numbers by descending score (ties by position) for the windows that match, at most `count`.
#[expect(
    clippy::cast_precision_loss,
    reason = "token counts stay far below 2^53, so the conversions are Python's int to float"
)]
fn best(windows: &[String], query: &str, count: usize) -> Vec<usize> {
    let counts: Vec<HashMap<String, usize>> = windows
        .iter()
        .map(|window| {
            tokenize(window)
                .into_iter()
                .fold(HashMap::new(), |mut counts, token| {
                    *counts.entry(token).or_insert(0) += 1;
                    counts
                })
        })
        .collect();
    let lengths: Vec<usize> = counts.iter().map(|c| c.values().sum()).collect();
    let average = lengths.iter().sum::<usize>() as f64 / windows.len() as f64;
    let mut terms: Vec<(String, f64)> = Vec::new();
    for term in tokenize(query) {
        if terms.iter().any(|(seen, _)| *seen == term) {
            continue;
        }
        let holding = counts.iter().filter(|c| c.contains_key(&term)).count();
        let idf = (1.0 + ((windows.len() - holding) as f64 + 0.5) / (holding as f64 + 0.5)).ln();
        terms.push((term, idf));
    }
    let mut scored: Vec<(f64, usize)> = Vec::new();
    for (index, (tf, length)) in counts.iter().zip(&lengths).enumerate() {
        let score = py_sum(terms.iter().filter_map(|(term, idf)| {
            let freq = *tf.get(term)? as f64;
            (average != 0.0).then(|| {
                idf * freq * K1_PLUS_ONE / (freq + K1 * (1.0 - B + B * *length as f64 / average))
            })
        }));
        if score > 0.0 {
            scored.push((score, index));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.truncate(count);
    let mut chosen: Vec<usize> = scored.into_iter().map(|(_, index)| index).collect();
    chosen.sort_unstable();
    chosen
}

/// The `count` best windows of `words` words of `text` for `query` (BM25, k1 1.2, b 0.75), in document order.
#[must_use]
pub fn passages(text: &str, query: &str, count: usize, words: usize) -> Found {
    let tokens: Vec<&str> = text.split(is_space).filter(|t| !t.is_empty()).collect();
    let total = tokens.len();
    let starts = starts(total, words);
    let span = |start: usize| &tokens[start..start.saturating_add(words).min(total)];
    let joined: Vec<String> = starts.iter().map(|s| span(*s).join(" ")).collect();
    let windows = best(&joined, query, count)
        .into_iter()
        .map(|i| Window {
            first: starts[i] + 1,
            last: starts[i].saturating_add(words).min(total),
            text: joined[i].clone(),
        })
        .collect();
    Found { total, windows }
}
