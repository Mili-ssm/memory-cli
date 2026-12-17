//! `unlinked_mentions`: typed notes whose body names a note (its title as a phrase of 4+ words, and for a
//! literature note `Surname ... YEAR`) without linking to it.
//!
//! Python's `re` is matched by hand: the pattern is a phrase of whole words (case-insensitive) or a surname and a
//! year (case-sensitive) at most 40 characters apart, `\b` and `\w` as Python reads them. Only text whose every
//! character is ASCII or one of a few punctuation and symbol ranges is searched: for any other character Python's
//! `\w` and its case folding are not reproduced, so the caller hands the call over.
//!
//! Links are removed first by `without_links`, whose pattern spells Python's Unicode `\s` out in full (not only
//! ASCII), so a link padded with U+00A0 or U+2028 is removed as Python removes it; this gate admits those two.

use super::super::Note;
use super::super::meta::{get, title};
use super::super::search::links::without_links;
use super::super::search::{Corpus, link_targets};
use crate::py::repr::repr_float;
use crate::yaml::Value;
use std::path::Path;

/// A title shorter than this (in words) is too generic to match as a phrase.
const MIN_TITLE_WORDS: usize = 4;
/// Characters allowed between the surname and the year.
const MAX_GAP: usize = 40;

/// Text the matcher does not reproduce Python's reading of.
#[derive(Debug, PartialEq, Eq)]
pub struct MentionUnsupported;

/// A character that is a word character for neither Python nor a reader of the ASCII table, or an ASCII one.
fn known(c: char) -> bool {
    c.is_ascii()
        || matches!(c, '\u{a0}' | '\u{ab}' | '\u{bb}' | '\u{d7}' | '\u{f7}'
            | '\u{2010}'..='\u{205e}' | '\u{2190}'..='\u{22ff}')
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Python's `str.split()` on ASCII text.
fn split_ascii(text: &str) -> Vec<&str> {
    text.split(|c: char| c.is_ascii_whitespace() || ('\x1c'..='\x1f').contains(&c) || c == '\x0b')
        .filter(|part| !part.is_empty())
        .collect()
}

/// What a note is looked for by.
struct Needle {
    phrase: Vec<String>,
    /// The surname and the year text of a literature note.
    author: Option<(Vec<char>, Vec<char>)>,
}

/// `_mention_pattern`; `Err` for a title, surname or year the matcher does not reproduce.
fn needle(note: &Note) -> Result<Needle, MentionUnsupported> {
    let title = title(note);
    if !title.chars().all(known) {
        return Err(MentionUnsupported);
    }
    let words: Vec<&str> = title
        .split(|c: char| !is_word(c))
        .filter(|w| !w.is_empty())
        .collect();
    let phrase = if words.len() >= MIN_TITLE_WORDS {
        words.iter().map(|w| (*w).to_owned()).collect()
    } else {
        Vec::new()
    };
    let mut author = None;
    if note.kind == "literature"
        && let Some(Value::List(authors)) = get(&note.meta, "authors")
        && let Some(first) = authors.first()
    {
        let Value::Str(first) = first else {
            return Err(MentionUnsupported);
        };
        if !first.is_ascii() {
            return Err(MentionUnsupported);
        }
        if let Some(surname) = split_ascii(first).last() {
            let year = match get(&note.meta, "year") {
                None | Some(Value::Null) => "None".to_owned(),
                Some(Value::Int(text) | Value::Str(text)) => text.clone(),
                Some(Value::Float(number)) => repr_float(*number),
                Some(_) => return Err(MentionUnsupported),
            };
            if !year.is_ascii() {
                return Err(MentionUnsupported);
            }
            author = Some((surname.chars().collect(), year.chars().collect()));
        }
    }
    Ok(Needle { phrase, author })
}

/// `\b` at `at` of `text`.
fn boundary(text: &[char], at: usize) -> bool {
    let before = at > 0 && is_word(text[at - 1]);
    let after = text.get(at).copied().is_some_and(is_word);
    before != after
}

fn occurs_at(text: &[char], at: usize, literal: &[char]) -> bool {
    text.get(at..at + literal.len()) == Some(literal)
        && boundary(text, at)
        && boundary(text, at + literal.len())
}

/// `\bsurname\b.{0,40}\byear\b` with `.` matching every character.
fn author_year(text: &[char], surname: &[char], year: &[char]) -> bool {
    (0..=text.len()).any(|at| {
        occurs_at(text, at, surname) && {
            let from = at + surname.len();
            (0..=MAX_GAP)
                .take_while(|gap| from + gap <= text.len())
                .any(|gap| occurs_at(text, from + gap, year))
        }
    })
}

/// The phrase as consecutive whole words of the text, whatever lies between them.
fn phrase_in(text: &str, phrase: &[String]) -> bool {
    if phrase.is_empty() {
        return false;
    }
    let words: Vec<&str> = text
        .split(|c: char| !is_word(c))
        .filter(|w| !w.is_empty())
        .collect();
    words.windows(phrase.len()).any(|run| {
        run.iter()
            .zip(phrase)
            .all(|(word, wanted)| word.eq_ignore_ascii_case(wanted))
    })
}

impl Needle {
    fn found_in(&self, text: &str) -> bool {
        phrase_in(text, &self.phrase)
            || self.author.as_ref().is_some_and(|(surname, year)| {
                author_year(&text.chars().collect::<Vec<_>>(), surname, year)
            })
    }
}

/// Typed notes whose body names `rel`'s note without linking to it, by path (links are removed before looking, so
/// the label of a link to another note is not a mention); `Ok(None)` when `rel` is not a note of `corpus`.
///
/// # Errors
/// [`MentionUnsupported`] when the text to read holds a character whose Python reading is not reproduced.
pub fn unlinked_mentions<'a>(
    root: &Path,
    corpus: &'a Corpus,
    rel: &str,
) -> Result<Option<Vec<&'a Note>>, MentionUnsupported> {
    let Some(note) = corpus.notes.iter().find(|n| n.rel == rel) else {
        return Ok(None);
    };
    let needle = needle(note)?;
    if needle.phrase.is_empty() && needle.author.is_none() {
        return Ok(Some(Vec::new()));
    }
    let mut found = Vec::new();
    for other in corpus.notes.iter().filter(|n| n.rel != rel) {
        let body = without_links(&other.body);
        if !body.chars().all(known) {
            return Err(MentionUnsupported);
        }
        if needle.found_in(&body) && !link_targets(root, other).contains(rel) {
            found.push(other);
        }
    }
    found.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(Some(found))
}
