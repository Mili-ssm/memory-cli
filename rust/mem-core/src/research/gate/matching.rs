//! The forbidden-term match of the web gate: `memories::scan::term_hits` and three more comparisons, because a term
//! that is spelled differently in a question still names the same thing to a reader.
//!
//! 1. the plain fold of `mem remember` (case, accents, white space), but with every term counting whatever its kind;
//! 2. the text with percent-escapes decoded and default-ignorable characters (soft hyphen, zero-width space and the
//!    like) removed;
//! 3. only for a term of at least [`MIN_LETTERS`] letters or digits: both sides reduced to letters and digits, with
//!    the letters NFKD does not split folded (`ł`, `ø`...), so `acme-corp`, `AcmeCorp` and `Łódź` for `Lodz` match;
//!    the match must start and end at a word boundary of the text, so a short term inside a longer word does not.
//!
//! A word that mixes Latin with Cyrillic or Greek letters is refused outright when there is a term to hide: a
//! look-alike letter defeats every comparison above and cannot be told from a typo.
//!
//! Every function is stricter than Python 3.12 or equal, never more lenient.

use crate::memories::scan::{Term, Uncertain, fold, vouched};
use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};

/// Shorter terms are compared only as the plain fold does: reduced to letters and digits they would hide in words.
const MIN_LETTERS: usize = 5;

/// Why a text matched.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Match {
    Term,
    MixedScript,
}

/// Default-ignorable code points (Unicode `Default_Ignorable_Code_Point`): invisible, so a term may hide them.
fn ignorable(c: char) -> bool {
    matches!(u32::from(c),
        0xad | 0x34f | 0x61c | 0x115f | 0x1160 | 0x17b4 | 0x17b5 | 0x180b..=0x180f
        | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0x3164
        | 0xfe00..=0xfe0f | 0xfeff | 0xffa0 | 0xfff0..=0xfff8
        | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0000..=0xe0fff)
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

/// The text as a reader sees it: escapes decoded, invisible characters gone.
fn visible(text: &str) -> Vec<char> {
    percent_decoded(text)
        .chars()
        .filter(|c| !ignorable(*c))
        .collect()
}

/// The letters and digits `c` stands for: NFKD without marks, case folded, the unsplit letters spelled out.
fn reduced(c: char) -> Result<Vec<char>, Uncertain> {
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
        match c {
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

fn reduce(text: &[char]) -> Result<Reduced, Uncertain> {
    let (mut chars, mut from) = (Vec::new(), Vec::new());
    for (index, c) in text.iter().enumerate() {
        let parts = reduced(*c)?;
        let last = parts.len().saturating_sub(1);
        for (n, part) in parts.into_iter().enumerate() {
            chars.push(part);
            from.push((index, n == 0, n == last));
        }
    }
    Ok(Reduced { chars, from })
}

/// Whether the match of `needle` at `start` begins and ends at a word boundary of `text`.
fn bounded(text: &[char], found: &Reduced, start: usize, len: usize) -> bool {
    let (first, begins, _) = found.from[start];
    let (last, _, ends) = found.from[start + len - 1];
    begins
        && ends
        && (first == 0 || !text[first - 1].is_alphanumeric())
        && text.get(last + 1).is_none_or(|c| !c.is_alphanumeric())
}

/// Rule 3 for one term: its letters and digits occur in the text at word boundaries.
fn spelled_apart(text: &[char], found: &Reduced, term: &str) -> Result<bool, Uncertain> {
    let needle = reduce(&visible(term))?.chars;
    if needle.len() < MIN_LETTERS || found.chars.len() < needle.len() {
        return Ok(false);
    }
    Ok(found
        .chars
        .windows(needle.len())
        .enumerate()
        .any(|(at, window)| window == needle && bounded(text, found, at, needle.len())))
}

fn script(c: char) -> Option<&'static str> {
    match u32::from(c) {
        0x41..=0x5a
        | 0x61..=0x7a
        | 0xc0..=0x24f
        | 0x1e00..=0x1eff
        | 0xff21..=0xff3a
        | 0xff41..=0xff5a => c.is_alphabetic().then_some("latin"),
        // Greek, then Cyrillic
        0x370..=0x3ff
        | 0x1f00..=0x1fff
        | 0x400..=0x52f
        | 0x1c80..=0x1c8f
        | 0x2de0..=0x2dff
        | 0xa640..=0xa69f => Some("other"),
        _ => None,
    }
}

/// A word (a run of letters and digits) that holds a Latin letter and a Cyrillic or Greek one.
fn mixes_scripts(text: &[char]) -> bool {
    text.split(|c| !c.is_alphanumeric()).any(|word| {
        let latin = word.iter().any(|c| script(*c) == Some("latin"));
        let other = word.iter().any(|c| script(*c) == Some("other"));
        latin && other
    })
}

/// Rule 1 and 2 for one term: its fold occurs in the fold of the text or of its visible form.
fn folded_in(texts: &[String], term: &str) -> Result<bool, Uncertain> {
    let wanted = fold(term)?;
    let plain = fold(&visible(term).iter().collect::<String>())?;
    Ok(
        (!wanted.is_empty() && texts.iter().any(|t| t.contains(&wanted)))
            || (!plain.is_empty() && texts.iter().any(|t| t.contains(&plain))),
    )
}

/// Why `text` may not go out, against `terms` of any kind and class.
///
/// # Errors
/// [`Uncertain`] for a character the Unicode tables of this build may not fold as Python 3.12 does.
pub(super) fn egress_match(text: &str, terms: &[Term]) -> Result<Option<Match>, Uncertain> {
    let seen = visible(text);
    let shown: String = seen.iter().collect();
    let texts = [fold(text)?, fold(&shown)?];
    if terms.is_empty() {
        return Ok(None);
    }
    let reduced_text = reduce(&seen)?;
    for term in terms {
        if folded_in(&texts, &term.text)? || spelled_apart(&seen, &reduced_text, &term.text)? {
            return Ok(Some(Match::Term));
        }
    }
    Ok(mixes_scripts(&seen).then_some(Match::MixedScript))
}
