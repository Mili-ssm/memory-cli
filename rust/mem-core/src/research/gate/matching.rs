//! The forbidden-term match of the web gate: `memories::scan::term_hits` and three more comparisons, because a term
//! that is spelled differently in a question still names the same thing to a reader.
//!
//! 1. the plain fold of `mem remember` (case, accents, white space), but with every term counting whatever its kind;
//! 2. the text with percent-escapes decoded and default-ignorable characters (soft hyphen, zero-width space and the
//!    like) removed;
//! 3. both sides reduced to letters and digits, with the letters NFKD does not split folded (`ł`, `ø`, `đ`, `æ`,
//!    `œ`, `ß`): a term of at least [`MIN_LETTERS`] letters or digits is looked for across the text, so `acme-corp`
//!    and `AcmeCorp` match, and a term of any length is looked for as a whole word, so `Łódź` matches `Lodz`; the
//!    match must start and end at a word boundary of the text (a change from lower to upper case or between a letter and a
//!    digit is one), so a short term inside a longer word does not; a term with a separator in it (`R2-D2`) needs no
//!    minimum length.
//!
//! The Cyrillic and Greek letters that look like Latin ones are folded to those too (both the text and the term),
//! and every comparison is made on the text as it is and with them folded, so `Zorb\u{441}o` is `Zorbco` and
//! `НОВАК БАНК` is `Новак-Банк`; a word that merely mixes scripts (`5μm`, `ΔT`) is not refused.
//!
//! Every function is stricter than Python 3.12 or equal, never more lenient.

use super::super::chars::ignorable;
use crate::memories::scan::{Term, Uncertain, fold, vouched};
use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};

/// Shorter terms are compared only as the plain fold does: reduced to letters and digits they would hide in words.
const MIN_LETTERS: usize = 5;

/// Cyrillic and Greek letters that read as a Latin one, upper and lower case, and the Latin letter they stand for.
const LOOKALIKES: &[(char, char)] = &[
    ('\u{410}', 'A'),
    ('\u{412}', 'B'),
    ('\u{415}', 'E'),
    ('\u{41a}', 'K'),
    ('\u{41c}', 'M'),
    ('\u{41d}', 'H'),
    ('\u{41e}', 'O'),
    ('\u{420}', 'P'),
    ('\u{421}', 'C'),
    ('\u{422}', 'T'),
    ('\u{425}', 'X'),
    ('\u{423}', 'Y'),
    ('\u{406}', 'I'),
    ('\u{408}', 'J'),
    ('\u{405}', 'S'),
    ('\u{51a}', 'Q'),
    ('\u{51c}', 'W'),
    ('\u{4c0}', 'I'),
    ('\u{430}', 'a'),
    ('\u{435}', 'e'),
    ('\u{43e}', 'o'),
    ('\u{440}', 'p'),
    ('\u{441}', 'c'),
    ('\u{445}', 'x'),
    ('\u{43a}', 'k'),
    ('\u{131}', 'i'),
    ('\u{443}', 'y'),
    ('\u{456}', 'i'),
    ('\u{458}', 'j'),
    ('\u{455}', 's'),
    ('\u{51b}', 'q'),
    ('\u{51d}', 'w'),
    ('\u{501}', 'd'),
    ('\u{4cf}', 'l'),
    ('\u{475}', 'v'),
    ('\u{4bb}', 'h'),
    ('\u{391}', 'A'),
    ('\u{392}', 'B'),
    ('\u{395}', 'E'),
    ('\u{396}', 'Z'),
    ('\u{397}', 'H'),
    ('\u{399}', 'I'),
    ('\u{39a}', 'K'),
    ('\u{39c}', 'M'),
    ('\u{39d}', 'N'),
    ('\u{39f}', 'O'),
    ('\u{3a1}', 'P'),
    ('\u{3a4}', 'T'),
    ('\u{3a5}', 'Y'),
    ('\u{3a7}', 'X'),
    ('\u{3f9}', 'C'),
    ('\u{37f}', 'J'),
    ('\u{3b1}', 'a'),
    ('\u{3b9}', 'i'),
    ('\u{3ba}', 'k'),
    ('\u{3bd}', 'v'),
    ('\u{3bf}', 'o'),
    ('\u{3c1}', 'p'),
    ('\u{3c4}', 't'),
    ('\u{3c5}', 'u'),
    ('\u{3c7}', 'x'),
    ('\u{3f2}', 'c'),
    ('\u{3f3}', 'j'),
    ('\u{3b3}', 'y'),
    ('\u{3c9}', 'w'),
    ('\u{3b7}', 'n'),
];

/// The Latin letter `c` looks like, or `c` itself.
fn lookalike(c: char) -> char {
    LOOKALIKES
        .iter()
        .find(|(from, _)| *from == c)
        .map_or(c, |(_, to)| *to)
}

fn hex(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

/// `%XX` escapes decoded as UTF-8 (a bad sequence becomes U+FFFD), again while that changes the text, three times at
/// most: `%2541` is `%41` is `A`.
fn percent_decoded(text: &str) -> String {
    let mut current = text.to_owned();
    for _ in 0..3 {
        let bytes = current.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            let escaped = (bytes[at] == b'%' && at + 2 < bytes.len())
                .then(|| hex(bytes[at + 1]).zip(hex(bytes[at + 2])))
                .flatten();
            if let Some((high, low)) = escaped {
                out.push(high * 16 + low);
                at += 3;
            } else {
                out.push(bytes[at]);
                at += 1;
            }
        }
        let decoded = String::from_utf8_lossy(&out).into_owned();
        if decoded == current {
            break;
        }
        current = decoded;
    }
    current
}

/// The text with escapes decoded and invisible characters removed, letters as they are: what the secret patterns
/// are tried on besides the text itself.
pub(super) fn unescaped(text: &str) -> String {
    percent_decoded(text)
        .chars()
        .filter(|c| !ignorable(*c))
        .collect()
}

/// The text as a reader sees it: escapes decoded, invisible characters gone, and with `mapped` look-alike letters
/// made Latin. Both readings are tried, because a term written wholly in Cyrillic or Greek only matches unmapped.
fn visible(text: &str, mapped: bool) -> Vec<char> {
    percent_decoded(text)
        .chars()
        .filter(|c| !ignorable(*c))
        .map(|c| if mapped { lookalike(c) } else { c })
        .collect()
}

/// The letters and digits `c` stands for: NFKD without marks, case folded, the unsplit letters spelled out.
///
/// With `mapped`, a look-alike letter is made Latin after the split too, so a letter that NFKD takes apart into one
/// (the Cyrillic yo is a Cyrillic ie and a mark) reads as the Latin one.
fn reduced(c: char, mapped: bool) -> Result<Vec<char>, Uncertain> {
    if !vouched(c) {
        return Err(Uncertain(
            "a character added to Unicode after Python 3.12 may fold differently",
        ));
    }
    let bare: String = std::iter::once(c)
        .nfkd()
        .filter(|c| canonical_combining_class(*c) == 0)
        .collect();
    let mut out = Vec::new();
    for c in caseless::default_case_fold_str(&bare).chars() {
        let c = if mapped {
            lookalike(c).to_ascii_lowercase()
        } else {
            c
        };
        match c {
            '\u{df}' => out.extend(['s', 's']),
            '\u{142}' => out.push('l'),
            '\u{f8}' => out.push('o'),
            '\u{111}' => out.push('d'),
            '\u{e6}' => out.extend(['a', 'e']),
            '\u{153}' => out.extend(['o', 'e']),
            c if c.is_alphanumeric() => out.push(c),
            _ => {}
        }
    }
    Ok(out)
}

/// The reduced characters of a text, each with the index of the character it came from and whether it is the first
/// and the last one of that character.
struct Reduced {
    chars: Vec<char>,
    from: Vec<(usize, bool, bool)>,
}

fn reduce(text: &[char], mapped: bool) -> Result<Reduced, Uncertain> {
    let (mut chars, mut from) = (Vec::new(), Vec::new());
    for (index, c) in text.iter().enumerate() {
        let parts = reduced(*c, mapped)?;
        let last = parts.len().saturating_sub(1);
        for (n, part) in parts.into_iter().enumerate() {
            chars.push(part);
            from.push((index, n == 0, n == last));
        }
    }
    Ok(Reduced { chars, from })
}

/// Whether a word of the text ends between `before` and `after`: at a character that is no letter or digit, a
/// lower-case letter followed by a capital (`AcmeCorp|Client`), or a letter next to a digit (`acmecorp|2`).
fn boundary(before: char, after: char) -> bool {
    !before.is_alphanumeric()
        || !after.is_alphanumeric()
        || (before.is_lowercase() && after.is_uppercase())
        || (before.is_numeric() != after.is_numeric())
}

/// Whether the match of `needle` at `start` begins and ends at a word boundary of `text`.
fn bounded(text: &[char], found: &Reduced, start: usize, len: usize) -> bool {
    let (first, begins, _) = found.from[start];
    let (last, _, ends) = found.from[start + len - 1];
    begins
        && ends
        && (first == 0 || boundary(text[first - 1], text[first]))
        && text
            .get(last + 1)
            .is_none_or(|next| boundary(text[last], *next))
}

/// A text read one way: its characters, their reduced form and its words.
struct Reading {
    mapped: bool,
    chars: Vec<char>,
    reduced: Reduced,
    words: Vec<Vec<char>>,
}

impl Reading {
    fn of(text: &str, mapped: bool) -> Result<Self, Uncertain> {
        let chars = visible(text, mapped);
        let reduced = reduce(&chars, mapped)?;
        let words = reduced_words(&chars, mapped)?;
        Ok(Self {
            mapped,
            chars,
            reduced,
            words,
        })
    }
}

/// Whether a term has a separator between its letters or digits (`R2-D2`): such a term is specific enough to be
/// looked for across the text at any length.
fn has_separator(term: &str) -> bool {
    term.trim_matches(|c: char| !c.is_alphanumeric())
        .chars()
        .any(|c| !c.is_alphanumeric())
}

/// Rule 3 for one term: its letters and digits are a whole word of the text (any length), or occur across the text
/// at word boundaries (a term of [`MIN_LETTERS`] or more, or one with a separator in it).
fn spelled_apart(text: &Reading, term: &str) -> Result<bool, Uncertain> {
    let needle = reduce(&visible(term, text.mapped), text.mapped)?.chars;
    if needle.is_empty() {
        return Ok(false);
    }
    if text.words.contains(&needle) {
        return Ok(true);
    }
    if (needle.len() < MIN_LETTERS && !has_separator(term))
        || text.reduced.chars.len() < needle.len()
    {
        return Ok(false);
    }
    Ok(text
        .reduced
        .chars
        .windows(needle.len())
        .enumerate()
        .any(|(at, window)| {
            window == needle && bounded(&text.chars, &text.reduced, at, needle.len())
        }))
}

/// The reduced form of each word (run of letters and digits) of the text.
fn reduced_words(text: &[char], mapped: bool) -> Result<Vec<Vec<char>>, Uncertain> {
    text.split(|c| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| reduce(word, mapped).map(|reduced| reduced.chars))
        .collect()
}

/// Rule 1 and 2 for one term: its fold, or the fold of its visible form (read either way), occurs in the fold of the
/// text or of its visible form (read either way).
fn folded_in(texts: &[String], term: &str) -> Result<bool, Uncertain> {
    let mut wanted = vec![fold(term)?];
    for mapped in [false, true] {
        wanted.push(fold(&visible(term, mapped).iter().collect::<String>())?);
    }
    Ok(wanted
        .iter()
        .filter(|w| !w.is_empty())
        .any(|w| texts.iter().any(|t| t.contains(w.as_str()))))
}

/// Whether `text` holds one of `terms`, so it may not go out: against `terms` of any kind and class.
///
/// # Errors
/// [`Uncertain`] for a character the Unicode tables of this build may not fold as Python 3.12 does.
pub(super) fn egress_match(text: &str, terms: &[Term]) -> Result<bool, Uncertain> {
    let shown = |mapped| visible(text, mapped).iter().collect::<String>();
    let texts = [fold(text)?, fold(&shown(false))?, fold(&shown(true))?];
    if terms.is_empty() {
        return Ok(false);
    }
    let readings = [Reading::of(text, false)?, Reading::of(text, true)?];
    for term in terms {
        if folded_in(&texts, &term.text)? {
            return Ok(true);
        }
        for reading in &readings {
            if spelled_apart(reading, &term.text)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
