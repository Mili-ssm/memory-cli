//! `unlinked_mentions`: typed notes whose body names a note (its title as a phrase of 4+ words, and for a
//! literature note `Surname ... YEAR`) without linking to it.
//!
//! The title is a phrase of whole words (case-insensitive), the surname and year (case-sensitive) lie at most 40
//! characters apart. A word character is a letter or digit of any script, or `_`. Links are removed first by
//! `without_links`.

use super::super::Note;
use super::super::meta::{get, title};
use super::super::search::links::without_links;
use super::super::search::{Corpus, link_targets};
use crate::yaml::{Value, python::str_of};
use std::path::Path;

/// A title shorter than this (in words) is too generic to match as a phrase.
const MIN_TITLE_WORDS: usize = 4;
/// Characters allowed between the surname and the year.
const MAX_GAP: usize = 40;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !is_word(c)).filter(|w| !w.is_empty())
}

/// The word whatever its case, letter by letter: `İ` (whose lowercase is `i` and a combining dot) equals `i`, and the
/// final `ς` equals `σ`, the lowercase of the same capital.
fn folded(word: &str) -> impl Iterator<Item = char> {
    word.chars()
        .filter_map(|c| c.to_lowercase().next())
        .map(|c| if c == 'ς' { 'σ' } else { c })
}

/// What a note is looked for by.
struct Needle {
    phrase: Vec<String>,
    /// The surname and the year text of a literature note.
    author: Option<(Vec<char>, Vec<char>)>,
}

/// The phrase ([`folded`]) and the author and year to look for.
fn needle(note: &Note) -> Needle {
    let title = title(note);
    let mut phrase: Vec<String> = words(&title).map(|w| folded(w).collect()).collect();
    if phrase.len() < MIN_TITLE_WORDS {
        phrase.clear();
    }
    let mut author = None;
    if note.kind == "literature"
        && let Some(Value::List(authors)) = get(&note.meta, "authors")
        && let Some(first) = authors.first()
        && let Some(surname) = str_of(first).split_whitespace().last()
    {
        let year = str_of(get(&note.meta, "year").unwrap_or(&Value::Null));
        author = Some((surname.chars().collect(), year.chars().collect()));
    }
    Needle { phrase, author }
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
    let words: Vec<&str> = words(text).collect();
    words.windows(phrase.len()).any(|run| {
        run.iter()
            .zip(phrase)
            .all(|(word, wanted)| folded(word).eq(wanted.chars()))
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
/// the label of a link to another note is not a mention); `None` when `rel` is not a note of `corpus`.
#[must_use]
pub fn unlinked_mentions<'a>(root: &Path, corpus: &'a Corpus, rel: &str) -> Option<Vec<&'a Note>> {
    let note = corpus.notes.iter().find(|n| n.rel == rel)?;
    let needle = needle(note);
    if needle.phrase.is_empty() && needle.author.is_none() {
        return Some(Vec::new());
    }
    let mut found: Vec<&Note> = corpus
        .notes
        .iter()
        .filter(|other| {
            other.rel != rel
                && needle.found_in(&without_links(&other.body))
                && !link_targets(root, other).contains(rel)
        })
        .collect();
    found.sort_by(|a, b| a.rel.cmp(&b.rel));
    Some(found)
}
