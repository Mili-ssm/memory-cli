//! The memories a text is about (`matching.py` `related_records`, memories only: the note stems of Python's second
//! argument are empty for every caller this port has): those whose claim is largely contained in the text, split into
//! strong and possible matches.
//!
//! Python's "already named" test is the regular expression `(?<![\w-])HANDLE(?![\w-])`, with `\w` of Python 3.12.

use super::{STRONG, containment, terms, token_set};
use crate::memories::{Memory, Unsupported};
use crate::py::chars::is_word;
use std::cmp::Ordering;

/// `POSSIBLE`: counted only, never named.
pub const POSSIBLE: f64 = 0.5;

/// A memory a text is about, with its containment score.
#[derive(Debug, Clone, PartialEq)]
pub struct Related {
    pub handle: String,
    pub score: f64,
}

/// Whether `c` is a character of `[\w-]` (`\w` of Python 3.12).
fn in_class(c: char) -> bool {
    c == '-' || is_word(c)
}

/// `re.search(rf"(?<![\w-]){re.escape(handle)}(?![\w-])", text)` is a match.
fn names(text: &str, handle: &str) -> Result<bool, Unsupported> {
    if handle.is_empty() {
        return Err(Unsupported::fixed("a memory with an empty handle"));
    }
    for (start, _) in text.char_indices() {
        if !text[start..].starts_with(handle) {
            continue;
        }
        let before = text[..start].chars().next_back();
        let after = text[start + handle.len()..].chars().next();
        if !before.into_iter().chain(after).any(in_class) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `related_records`: `(strong, possible)`, best first (ties by handle), of the memories live on `today` whose claim
/// is contained in `text` with at least `POSSIBLE`; a memory whose handle `text` already names is left out.
///
/// # Errors
/// [`Unsupported`] for a memory with an empty handle.
pub fn related_records(
    memories: &[&Memory],
    today: &str,
    text: &str,
) -> Result<(Vec<Related>, Vec<Related>), Unsupported> {
    let text_tokens = token_set(text);
    let mut found = Vec::new();
    for memory in memories.iter().filter(|m| m.is_live(today)) {
        if names(text, &memory.handle)? {
            continue;
        }
        let score = containment(&terms(&token_set(&memory.claim)), &text_tokens);
        if score >= POSSIBLE {
            found.push(Related {
                handle: memory.handle.clone(),
                score,
            });
        }
    }
    found.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.handle.cmp(&b.handle))
    });
    Ok(found.into_iter().partition(|r| r.score >= STRONG))
}

#[cfg(test)]
mod tests {
    use super::{names, related_records};
    use crate::memories::{Memory, Scope};

    fn memory(handle: &str, claim: &str) -> Memory {
        let mut memory = Memory::base(Scope::Project, handle);
        memory.claim = claim.to_owned();
        memory
    }

    #[test]
    fn a_handle_is_named_only_as_a_whole_token() {
        assert_eq!(names("see m:retry-keys now", "retry-keys"), Ok(true));
        assert_eq!(names("retry-keys", "retry-keys"), Ok(true));
        for text in ["xretry-keys", "retry-keys-2", "retry-keys_", "-retry-keys"] {
            assert_eq!(names(text, "retry-keys"), Ok(false), "{text}");
        }
        assert_eq!(names("aa", "aa"), Ok(true));
        assert_eq!(names("retry-keys\u{5d0}", "retry-keys"), Ok(false));
        assert_eq!(names("retry-keys\u{3b1}", "retry-keys"), Ok(false));
        assert_eq!(names("retry-keys\u{2014}", "retry-keys"), Ok(true));
    }

    #[test]
    fn bands_order_and_exclusions() {
        let mut ended = memory("ended", "alpha beta gamma delta");
        ended.valid_until = Some("2026-12-01".to_owned());
        let memories = [
            memory("b-strong", "alpha beta gamma delta"),
            memory("a-strong", "alpha beta gamma delta"),
            memory("half", "alpha beta zeta eta"),
            memory("none", "zeta eta theta iota"),
            memory("quoted", "alpha beta gamma delta"),
            ended,
        ];
        let refs: Vec<&Memory> = memories.iter().collect();
        let (strong, possible) =
            related_records(&refs, "2026-12-05", "alpha beta gamma delta m:quoted").expect("sure");
        let handles = |list: &[super::Related]| -> Vec<String> {
            list.iter().map(|r| r.handle.clone()).collect()
        };
        assert_eq!(handles(&strong), ["a-strong", "b-strong"]);
        assert_eq!(handles(&possible), ["half"]);
    }
}
