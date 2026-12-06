//! The text rules of `mem remember` that Python writes with `unicodedata` and `re`: the file name of a claim
//! (`model.slug_of`), the equality of two claims (`remember._same_claim`), the look-alike memories it names
//! (`matching.match_memories`) and the screen for the secret scan (`terms.secret_in`).
//!
//! The secret scan is not ported: [`may_hold_secret`] answers true for every text Python's scan could refuse (and
//! for some it would not), and the command then goes to Python before it writes anything. The differential test
//! of `__remember-text` checks the claim of being a superset against Python's own scan.

use crate::memories::{Memory, is_stopword, quarantined, tokenize};
use crate::py::is_space;
use std::cmp::Ordering;
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

/// The non-ASCII characters whose case folding, NFKD form and word class this port and Python agree on across the
/// Unicode versions of both (`tests/parity/test_remember_text.py` compares them one by one): blocks that have held
/// no new letter or mark for a long time, and symbols. A text with any other character is [`uncertain`], and the
/// command then goes to Python.
const STABLE: [(u32, u32); 15] = [
    (0x00A0, 0x02FF),
    (0x0370, 0x03FF),
    (0x0400, 0x04FF),
    (0x2000, 0x206F),
    (0x20A0, 0x20BF),
    (0x2100, 0x214F),
    (0x2190, 0x23FF),
    (0x2500, 0x27BF),
    (0x3000, 0x30FF),
    (0x4E00, 0x9FA5),
    (0xAC00, 0xD7A3),
    (0xFF01, 0xFF5E),
    (0x1F300, 0x1FAFF),
    (0x2B00, 0x2BFF),
    (0x2900, 0x297F),
];

/// Whether `text` holds a character outside [`STABLE`] (ASCII is always stable).
#[must_use]
pub fn uncertain(text: &str) -> bool {
    text.chars().any(|c| {
        !c.is_ascii()
            && !STABLE
                .iter()
                .any(|(low, high)| (*low..=*high).contains(&u32::from(c)))
    })
}

const SLUG_WORDS: usize = 8;
const SLUG_LENGTH: usize = 60;

/// `slug_of`: up to eight `[a-z0-9]+` words of the claim after NFKD, ASCII only, joined by `-` and cut to 60
/// characters; `memory` when nothing is left.
#[must_use]
pub fn slug_of(claim: &str) -> String {
    let ascii: String = claim
        .nfkd()
        .filter(char::is_ascii)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let words: Vec<&str> = ascii
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|word| !word.is_empty())
        .take(SLUG_WORDS)
        .collect();
    let joined = words.join("-");
    let cut = joined.get(..SLUG_LENGTH).unwrap_or(&joined);
    let slug = cut.trim_matches('-');
    if slug.is_empty() {
        "memory".to_owned()
    } else {
        slug.to_owned()
    }
}

/// `re.findall(r"\w+", text.casefold())`: Python's word characters are the letters and numbers of Unicode and `_`.
#[must_use]
pub fn words(text: &str) -> Vec<String> {
    caseless::default_case_fold_str(text)
        .split(|c: char| !(c == '_' || c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `_same_claim`: the claims hold the same words in the same order, or, with no word at all, the same stripped text.
#[must_use]
pub fn same_claim(a: &str, b: &str) -> bool {
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() && wb.is_empty() {
        crate::py::strip(a) == crate::py::strip(b)
    } else {
        wa == wb
    }
}

/// Characters Python's `IGNORECASE` matches with an ASCII letter of a keyword; no screen reasons about them.
const FOLDING: [char; 4] = ['\u{17f}', '\u{212a}', '\u{130}', '\u{131}'];

fn skip_gap(rest: &str) -> &str {
    rest.trim_start_matches(|c: char| is_space(c) || c.is_whitespace())
}

/// An assignment the scan names: a keyword, an optional quote, spaces, then `:` or `=`.
fn assigns(lower: &str, key: &str) -> bool {
    lower.match_indices(key).any(|(at, _)| {
        let rest = &lower[at + key.len()..];
        let rest = rest.strip_prefix(['"', '\'']).unwrap_or(rest);
        skip_gap(rest).starts_with([':', '='])
    })
}

/// `api[_-]?key`.
fn api_key(lower: &str) -> bool {
    ["apikey", "api_key", "api-key"]
        .iter()
        .any(|key| assigns(lower, key))
}

/// The secret pattern of `sk-` (not after a letter or digit, then 20 characters of `[A-Za-z0-9_-]`).
fn sk_key(text: &str) -> bool {
    text.match_indices("sk-").any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let tail = &text[at + 3..];
        before.is_none_or(|c| !c.is_ascii_alphanumeric())
            && tail
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .count()
                >= 20
    })
}

/// A credential in a URL: after `://`, a user, `:`, a password and `@` before any `/`.
fn url_credential(text: &str) -> bool {
    text.match_indices("://").any(|(at, _)| {
        let segment = text[at + 3..]
            .split(|c: char| c == '/' || c.is_ascii_whitespace())
            .next()
            .unwrap_or("");
        segment
            .find(':')
            .is_some_and(|colon| segment[colon..].contains('@'))
    })
}

fn screen_one(text: &str) -> bool {
    if text.contains(FOLDING) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    ["-----begin ", "akia", "github_pat_", "xox"]
        .iter()
        .any(|prefix| lower.contains(prefix))
        || ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
            .iter()
            .any(|prefix| lower.contains(prefix))
        || sk_key(text)
        || url_credential(text)
        || ["password", "passwd", "secret", "token"]
            .iter()
            .any(|key| assigns(&lower, key))
        || api_key(&lower)
}

/// Whether `secret_in(texts)` may be refused: each text and all of them joined by a line break, as the scan reads
/// them. True for more texts than the scan refuses, never for fewer.
#[must_use]
pub fn may_hold_secret(texts: &[&str]) -> bool {
    texts.iter().any(|text| screen_one(text)) || screen_one(&texts.join("\n"))
}

/// `match_memories` for live memories that are not in quarantine: those holding at least half (rounded up) of the
/// non-stop-word terms of `claim`, best first, three at most. `None` when a record's order cannot be decided here
/// (an observed count that is not plain digits).
#[must_use]
pub(super) fn related<'a>(memories: &[&'a Memory], claim: &str) -> Option<Vec<&'a Memory>> {
    let terms: HashSet<String> = tokenize(claim)
        .into_iter()
        .filter(|t| !is_stopword(t))
        .collect();
    if terms.is_empty() {
        return Some(Vec::new());
    }
    let need = terms.len().div_ceil(2);
    let mut scored = Vec::new();
    for memory in memories.iter().copied().filter(|m| m.error.is_none()) {
        let in_claim = tokenize(&memory.claim)
            .into_iter()
            .filter(|t| terms.contains(t))
            .collect::<HashSet<_>>()
            .len();
        let whole = format!(
            "{} {} {}",
            memory.claim,
            memory.context.as_deref().unwrap_or(""),
            memory.body
        );
        let overall = tokenize(&whole)
            .into_iter()
            .filter(|t| terms.contains(t))
            .collect::<HashSet<_>>()
            .len();
        if overall >= need {
            if !memory.observed.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            scored.push((memory, in_claim, overall));
        }
    }
    scored.sort_by(|(a, a_claim, a_all), (b, b_claim, b_all)| {
        b_claim
            .cmp(a_claim)
            .then_with(|| b_all.cmp(a_all))
            .then_with(|| count_order(&b.observed, &a.observed))
            .then_with(|| b.created.cmp(&a.created))
            .then_with(|| a.handle.cmp(&b.handle))
    });
    Some(scored.into_iter().take(3).map(|(m, _, _)| m).collect())
}

/// The order of two counts written as decimal digits.
fn count_order(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// The memories a reader may be shown: live and not a global lesson still in quarantine.
#[must_use]
pub(super) fn readable<'a>(live: &[&'a Memory]) -> Vec<&'a Memory> {
    live.iter().copied().filter(|m| !quarantined(m)).collect()
}

#[cfg(test)]
mod tests {
    use super::{may_hold_secret, same_claim, slug_of, words};

    #[test]
    fn slugs_keep_ascii_words_and_fall_back() {
        assert_eq!(slug_of("Café, ñandú — 日本語 ✓"), "cafe-nandu");
        assert_eq!(slug_of("日本語"), "memory");
        assert_eq!(slug_of("a b c d e f g h i j"), "a-b-c-d-e-f-g-h");
        assert_eq!(slug_of("½ ﬁne"), "12-fine");
        let long = "x".repeat(70);
        assert_eq!(slug_of(&long).len(), 60);
        assert_eq!(slug_of(&format!("{} y", "z".repeat(59))), "z".repeat(59));
    }

    #[test]
    fn claims_are_the_same_by_their_words() {
        assert!(same_claim("The  Cat, sat!", "the cat sat"));
        assert!(same_claim("Straße", "STRASSE"));
        assert!(!same_claim("the cat", "the cats"));
        assert!(same_claim("?!", " ?! "));
        assert!(!same_claim("?!", "?!?"));
        assert_eq!(words("a_b c"), ["a_b", "c"]);
    }

    #[test]
    fn the_screen_holds_what_the_scan_refuses() {
        for secret in [
            "-----BEGIN RSA PRIVATE KEY-----",
            "AKIAABCDEFGHIJKLMNOP",
            "ghp_abcdefghijklmnopqrstu",
            "sk-abcdefghijklmnopqrstuvwx",
            "xoxb-1234567890",
            "https://user:pw@host/x",
            "password = hunter2hunter2",
            "the API_KEY: abcdefgh",
            "token=\"abcdefghij\"",
        ] {
            assert!(may_hold_secret(&["fine", secret]), "{secret}");
        }
        for plain in [
            "A plain claim about risk-parity and tokens",
            "see https://example.org/a",
            "the key to it",
        ] {
            assert!(!may_hold_secret(&[plain]), "{plain}");
        }
    }
}
