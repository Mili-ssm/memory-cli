//! A finding against the quote it rests on (`finding_problem`): the claim may not say more than its quote, nor the
//! opposite of it.

use super::text::normalize;
use crate::memories::flagged_words;
use crate::memories::{containment, terms, token_set};
use crate::py;
use std::collections::HashSet;

/// Share of a finding's content words that its quote must hold.
const MIN_FINDING_WORDS: f64 = 0.7;

/// Stricter than Python: the texts cannot be compared exactly as Python 3.12 does, so the finding is refused.
const UNJUDGED: &str = "the claim and its quote cannot be compared here (a character this build reads differently from Python)";

/// `_NUMBER.findall` (`\d+(?:[.,]\d+)*`) over text that holds no digit but ASCII ones: the numbers as written.
fn numbers(text: &str) -> HashSet<&str> {
    let bytes = text.as_bytes();
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let mut found = HashSet::new();
    let mut at = 0;
    while at < bytes.len() {
        let first = digits(at);
        if first == 0 {
            at += 1;
            continue;
        }
        let mut end = at + first;
        while matches!(bytes.get(end), Some(b'.' | b',')) {
            let more = digits(end + 1);
            if more == 0 {
                break;
            }
            end += 1 + more;
        }
        found.insert(&text[at..end]);
        at = end;
    }
    found
}

/// `_SENTENCE.split`: the text cut after each run of white space that follows `.`, `!` or `?`.
fn sentences(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut previous: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if py::is_space(c) && matches!(previous, Some('.' | '!' | '?')) {
            let mut end = at + c.len_utf8();
            while let Some(&(next, d)) = chars.peek() {
                if !py::is_space(d) {
                    break;
                }
                end = next + d.len_utf8();
                chars.next();
            }
            parts.push(&text[start..at]);
            start = end;
            previous = Some(' ');
        } else {
            previous = Some(c);
        }
    }
    parts.push(&text[start..]);
    parts
}

/// A non-ASCII character that may be a decimal digit: Python's `\d` matches those of Unicode 15.0, which this build
/// cannot list exactly, so any character it calls numeric counts.
fn has_unsure_digit(text: &str) -> bool {
    text.chars().any(|c| !c.is_ascii() && c.is_numeric())
}

/// `finding_problem`: why a finding says more than its quote or says the opposite: a number of the claim missing from
/// the quote, fewer than 70% of the claim's content words in it, or a negation or opposite present on only one side
/// of the claim and the sentence of the quote it rests on. `None` when it is covered.
#[must_use]
pub fn finding_problem(claim: &str, quote: &str) -> Option<&'static str> {
    let (Ok(claim_plain), Ok(quote_plain)) = (normalize(claim), normalize(quote)) else {
        return Some(UNJUDGED);
    };
    if has_unsure_digit(&claim_plain) || has_unsure_digit(&quote_plain) {
        return Some(UNJUDGED);
    }
    if !numbers(&claim_plain).is_subset(&numbers(&quote_plain)) {
        return Some("a number of the claim is not in its quote");
    }
    let claim_terms = terms(&token_set(claim));
    if containment(&claim_terms, &token_set(quote)) < MIN_FINDING_WORDS {
        return Some(
            "the claim says more than its quote (under 70% of its content words are in it)",
        );
    }
    let mut rests_on = "";
    let mut best = -1.0;
    for sentence in sentences(py::strip(quote)) {
        let share = containment(&claim_terms, &token_set(sentence));
        if share > best {
            (best, rests_on) = (share, sentence);
        }
    }
    flagged_words(claim, rests_on)
        .iter()
        .any(|word| !word.chars().any(|c| c.is_ascii_digit()))
        .then_some("the claim and its quote differ by a negation or an opposite")
}
