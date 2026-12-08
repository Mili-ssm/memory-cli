//! The block of knowledge notes that may say the same or the opposite (`_note_pairs`, `_curate_notes_same`).

use super::{Note, flat, handle, text_of};
use crate::files::code_points;
use crate::memories::{STRONG, containment, differing_words, terms, token_set};
use crate::notes::meta::get;
use crate::yaml::Value;
use std::cmp::Ordering;
use std::collections::BTreeSet;

fn listed<'a>(note: &'a Note, key: &str) -> Vec<&'a str> {
    match get(&note.meta, key) {
        Some(Value::List(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::Str(s) => Some(s.as_str()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// `_note_line`.
fn line(note: &Note) -> String {
    format!(
        "  {}  [{}, {}]  {}",
        handle(&note.rel),
        text_of(note, "confidence"),
        text_of(note, "updated"),
        flat(note, "claim")
    )
}

/// `_differ_in`.
fn differ_in(a: &str, b: &str) -> String {
    let words = differing_words(a, b);
    if words.is_empty() {
        "differ in: wording only".to_owned()
    } else {
        format!("differ in: {}", words.join(", "))
    }
}

/// `_note_pairs`, printed: the closest pair first.
pub(super) fn block(live: &[&Note]) -> Vec<String> {
    let mut notes: Vec<&Note> = live
        .iter()
        .copied()
        .filter(|n| n.kind == "knowledge")
        .collect();
    notes.sort_by(|a, b| code_points(handle(&a.rel)).cmp(code_points(handle(&b.rel))));
    let claims: Vec<String> = notes.iter().map(|n| text_of(n, "claim")).collect();
    let tokens: Vec<_> = claims.iter().map(|c| token_set(c)).collect();
    let terms_of: Vec<_> = tokens.iter().map(terms).collect();
    let topics: Vec<BTreeSet<&str>> = notes
        .iter()
        .map(|n| listed(n, "topics").into_iter().collect())
        .collect();
    let mut found: Vec<(f64, usize, usize)> = Vec::new();
    for (i, a) in notes.iter().enumerate() {
        for (j, b) in notes.iter().enumerate().skip(i + 1) {
            if topics[i].is_disjoint(&topics[j]) {
                continue;
            }
            if listed(a, "distinct_from").contains(&handle(&b.rel))
                || listed(b, "distinct_from").contains(&handle(&a.rel))
            {
                continue;
            }
            let score =
                containment(&terms_of[i], &tokens[j]).max(containment(&terms_of[j], &tokens[i]));
            if score >= STRONG {
                found.push((score, i, j));
            }
        }
    }
    if found.is_empty() {
        return Vec::new();
    }
    let by_handle = |k: usize| code_points(handle(&notes[k].rel));
    found.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(Ordering::Equal)
            .then_with(|| by_handle(x.1).cmp(by_handle(y.1)))
            .then_with(|| by_handle(x.2).cmp(by_handle(y.2)))
    });
    let mut out = vec![
        "notes that say the same or the opposite? (decide: mem unify <keep> <other> --body-file \u{2026}, mem distinct <a> <b>, or leave)"
            .to_owned(),
    ];
    for (_, i, j) in found {
        out.push(line(notes[i]));
        out.push(line(notes[j]));
        out.push(format!("  {}", differ_in(&claims[i], &claims[j])));
    }
    out
}
