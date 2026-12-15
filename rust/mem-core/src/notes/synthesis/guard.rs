//! The guards of `mem synthesis edit` (`syntheses/edit.py` `_guard_shown`, `_guard_references`, `_guard_shrink`): a
//! rewrite is refused when it was written from the reader's form of the part, drops a reference of a sentence it
//! keeps, or drops too much.
//!
//! A part with a `[` in it is read by the parser of `references.rs`, which judges ASCII text with no code (any other
//! is [`Refused::Unjudged`]); a part without one has no reference, so no guard can find one lost.

use super::references::{self, Found, RefSpan};
use super::section::{Refused, sources_line};
use super::sources::links;
use super::units::{note_key, without_all_references, without_references};
use super::verdict::judged;
use crate::py;
use crate::py::repr::repr_str;

const MIN_SENTENCE_WORDS: usize = 6;
const SHRINK_RATIO: f64 = 0.8;
const UNJUDGED: &str = "a part with references this port does not judge";

fn unjudged<T>() -> Result<T, Refused> {
    Err(Refused::Unjudged(UNJUDGED))
}

/// The parse of a part with a `[` in it.
fn parsed(text: &str) -> Result<Found, Refused> {
    if !judged(text) {
        return unjudged();
    }
    let found = references::parse(text);
    if found.unjudged {
        return unjudged();
    }
    Ok(found)
}

/// The references that belong to the unit `span`, by position (`Unit.refs`).
fn owned(found: &Found, span: (usize, usize)) -> Vec<&RefSpan> {
    let mut refs: Vec<&RefSpan> = found
        .refs
        .iter()
        .filter(|r| (span.0..span.1).contains(&r.start) && !found.orphan_starts.contains(&r.start))
        .collect();
    refs.sort_by_key(|r| r.start);
    refs
}

/// `units.without_references(text)` of a part (the text itself when it has no `[`).
fn bare(text: &str) -> Result<String, Refused> {
    if !text.contains('[') {
        return Ok(text.to_owned());
    }
    without_all_references(text).map_or_else(unjudged, Ok)
}

fn target_of<'a>(text: &'a str, r: &RefSpan) -> &'a str {
    &text[r.label_end + 2..r.end - 1]
}

/// `document.source_numbers`: the place (from 1) of each note on the part's `Sources:` line, by its key.
fn source_numbers(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (_, target) in links(sources_line(text).unwrap_or("")) {
        if references::is_ref(target) {
            let key = note_key(target);
            if !found.contains(&key) {
                found.push(key);
            }
        }
    }
    found
}

/// The unit with its `Sources:` line numbered (`[n] ` before each note link that has a place) and where that line
/// starts; `None` for a unit with no such line or no numbers.
fn numbered_sources(unit: &str, numbers: &[String]) -> Option<(String, usize)> {
    let line = sources_line(unit).filter(|_| !numbers.is_empty())?;
    let at = unit.rfind(line)?;
    let mut numbered = String::new();
    let mut pos = 0;
    for (range, target) in links(line) {
        numbered.push_str(&line[pos..range.start]);
        if let Some(place) = numbers.iter().position(|key| *key == note_key(target)) {
            numbered.extend(["[", &(place + 1).to_string(), "] "]);
        }
        pos = range.start;
    }
    numbered.push_str(&line[pos..]);
    Some((
        format!("{}{numbered}{}", &unit[..at], &unit[at + line.len()..]),
        at,
    ))
}

/// `document.shown(unit, numbers)`: the unit as a reader gets it.
fn shown(unit: &str, numbers: &[String]) -> Result<String, Refused> {
    let found = parsed(unit)?;
    let mut every: Vec<&RefSpan> = found.refs.iter().collect();
    every.sort_by_key(|r| r.start);
    // each note on the `Sources:` line carries its number; Python cuts the references at their places in the text as
    // it was, so a reference at or after that line (it holds none unless it is odd) is not judged
    let numbered = numbered_sources(unit, numbers);
    if numbered
        .as_ref()
        .is_some_and(|(_, at)| every.iter().any(|r| r.end > *at))
    {
        return Err(Refused::Unjudged("a reference on the Sources line"));
    }
    let unit = numbered.as_ref().map_or(unit, |(text, _)| text.as_str());
    let (mut out, mut pos) = (String::new(), 0);
    for r in every {
        let label = &unit[r.start + 1..r.label_end];
        let seen = match numbers
            .iter()
            .position(|key| *key == note_key(target_of(unit, r)))
        {
            None => format!("[{}]", if label.is_empty() { "note" } else { label }),
            Some(at) if r.trailing => format!("[{}]", at + 1),
            Some(at) => py::strip(&format!("{label} [{}]", at + 1)).to_owned(),
        };
        out.push_str(&unit[pos..r.start]);
        out.push_str(&seen);
        pos = r.end;
    }
    out.push_str(&unit[pos..]);
    Ok(out)
}

/// Whether `needle` stands in `flat` with no `(` right after it (`re.search(re.escape(needle) + r"(?!\()")`).
fn found_without_paren(flat: &str, needle: &str) -> bool {
    let mut from = 0;
    while let Some(at) = flat[from..].find(needle).map(|n| n + from) {
        if !flat[at + needle.len()..].starts_with('(') {
            return true;
        }
        from = at + flat[at..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// `_guard_shown`: refuse a new part written from `shown` of the old one.
fn guard_shown(old: &str, new: &str) -> Result<(), Refused> {
    if !old.contains('[') {
        return Ok(());
    }
    let found = parsed(old)?;
    let numbers = source_numbers(old);
    let flat = py::squash(new);
    for (n, &(a, b)) in found.units.iter().enumerate() {
        let refs = owned(&found, (a, b));
        if refs.is_empty() {
            continue;
        }
        let needle = py::squash(&shown(&old[a..b], &numbers)?);
        if found_without_paren(&flat, &needle) {
            let plain = py::squash(&without_references(old, (a, b), refs));
            let mut quoted = String::new();
            repr_str(&mut quoted, &plain.chars().take(60).collect::<String>());
            return Err(Refused::Message(format!(
                "the new text has only the number or label of a reference of the stored part (unit {}: {quoted}); start from `mem show <part> --stored`, which prints the references with their links.",
                n + 1
            )));
        }
    }
    Ok(())
}

/// `_guard_references`: refuse a new part that loses a reference of a sentence (or table row) it keeps word for word.
fn guard_references(old: &str, new: &str) -> Result<(), Refused> {
    if !old.contains('[') {
        return Ok(());
    }
    let old_found = parsed(old)?;
    if old_found.refs.is_empty() {
        return Ok(());
    }
    let mut kept: Vec<(String, Vec<String>)> = Vec::new();
    let found = parsed(new)?;
    for &(a, b) in &found.units {
        let refs = owned(&found, (a, b));
        let key = py::squash(&without_references(new, (a, b), refs.clone()));
        let files = refs.iter().map(|r| file_part(new, r));
        match kept.iter_mut().find(|(k, _)| *k == key) {
            Some((_, held)) => held.extend(files),
            None => kept.push((key, files.collect())),
        }
    }
    for (n, &(a, b)) in old_found.units.iter().enumerate() {
        let refs = owned(&old_found, (a, b));
        let key = py::squash(&without_references(old, (a, b), refs.clone()));
        let Some((_, held)) = kept.iter().find(|(k, _)| *k == key) else {
            continue;
        };
        let mut gone: Vec<String> = Vec::new();
        for r in refs {
            let file = file_part(old, r);
            if !held.contains(&file) && !gone.contains(&file) {
                gone.push(file);
            }
        }
        if let Some(first) = gone.first() {
            let short: String = key.chars().take(60).collect();
            let mut quoted = String::new();
            repr_str(&mut quoted, &short);
            return Err(Refused::Message(format!(
                "the new text drops the reference {first} from a sentence it keeps unchanged (unit {}: {quoted}); use --drop-references if that is meant.",
                n + 1
            )));
        }
    }
    Ok(())
}

/// The file part of a reference target.
fn file_part(text: &str, r: &RefSpan) -> String {
    target_of(text, r)
        .split('#')
        .next()
        .unwrap_or("")
        .to_owned()
}

/// `_sentences`: the sentences of at least six words, white space collapsed and lower-cased.
fn sentences(text: &str) -> Vec<String> {
    text.split(['.', '!', '?', '\n'])
        .map(|piece| py::squash(piece).to_lowercase())
        .filter(|s| s.split(' ').filter(|w| !w.is_empty()).count() >= MIN_SENTENCE_WORDS)
        .collect()
}

fn unique<T: PartialEq + Clone>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// `_guard_shrink` for a part: refuse a text that drops over 20% of the words, a link or a sentence of the old one.
fn guard_shrink(old: &str, new: &str, drop_references: bool) -> Result<(), Refused> {
    let (old_words, new_words) = (py::word_count(old), py::word_count(new));
    let dropped = old_words.saturating_sub(new_words);
    let kept_links: Vec<&str> = links(new).into_iter().map(|(_, t)| t).collect();
    let mut lost = unique(
        links(old)
            .into_iter()
            .map(|(_, t)| t)
            .filter(|t| !kept_links.contains(t)),
    );
    if drop_references {
        if lost.iter().any(|t| t.contains('%')) {
            return Err(Refused::Unjudged("a link with a % escape"));
        }
        lost.retain(|t| !references::is_ref(t));
    }
    let (old_plain, new_plain) = (bare(old)?, bare(new)?);
    let kept = sentences(&new_plain);
    let gone = unique(
        sentences(&old_plain)
            .into_iter()
            .filter(|s| !kept.contains(s)),
    );
    #[allow(clippy::cast_precision_loss, reason = "word counts are far below 2^52")]
    let shrunk = (new_words as f64) < SHRINK_RATIO * (old_words as f64);
    if lost.is_empty() && gone.is_empty() && !shrunk {
        return Ok(());
    }
    Err(Refused::Message(shrink_message(dropped, gone.len(), &lost)))
}

/// The refusal of a shrinking text: what it drops, as `_guard_shrink` words it.
fn shrink_message(dropped: usize, gone: usize, lost: &[&str]) -> String {
    let mut parts: Vec<String> = [(dropped, "words"), (gone, "sentences")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, name)| format!("{n} {name}"))
        .collect();
    if !lost.is_empty() {
        parts.push(format!("the links {}", lost.join(", ")));
    }
    let what = match parts.split_last() {
        Some((end, [])) => end.clone(),
        Some((end, head)) => format!("{} and {end}", head.join(", ")),
        None => String::new(),
    };
    format!("the new text drops {what}; use --shrink if that is meant.")
}

/// `_guard_shrink` for a text that is no part (a note's section or claim): the texts are compared as they are,
/// references and all; `with_sentences` is false for a one-sentence field. `Err` is Python's message.
pub(in crate::notes) fn plain_shrink(
    old: &str,
    new: &str,
    with_sentences: bool,
) -> Result<(), String> {
    let (old_words, new_words) = (py::word_count(old), py::word_count(new));
    let kept_links: Vec<&str> = links(new).into_iter().map(|(_, t)| t).collect();
    let lost = unique(
        links(old)
            .into_iter()
            .map(|(_, t)| t)
            .filter(|t| !kept_links.contains(t)),
    );
    let gone = if with_sentences {
        let kept = sentences(new);
        unique(sentences(old).into_iter().filter(|s| !kept.contains(s))).len()
    } else {
        0
    };
    #[allow(clippy::cast_precision_loss, reason = "word counts are far below 2^52")]
    let shrunk = (new_words as f64) < SHRINK_RATIO * (old_words as f64);
    if lost.is_empty() && gone == 0 && !shrunk {
        return Ok(());
    }
    Err(shrink_message(
        old_words.saturating_sub(new_words),
        gone,
        &lost,
    ))
}

/// The guards of `edit_section`, in Python's order: `shown`, then the references (unless `drop_references`), then
/// the shrink (unless `shrink`).
pub(super) fn edit_guard(
    old: &str,
    new: &str,
    (shrink, drop_references): (bool, bool),
) -> Result<(), Refused> {
    guard_shown(old, new)?;
    if !drop_references {
        guard_references(old, new)?;
    }
    if !shrink {
        guard_shrink(old, new, drop_references)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
