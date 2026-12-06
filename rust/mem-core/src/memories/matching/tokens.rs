//! Tokens and terms: how a claim is cut into words and how much of one claim another holds
//! (`memories/matching.py`: `tokenize`, `STOPWORDS`, `_terms`, `_containment_of_terms`).

use std::collections::HashSet;
use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};

/// The fewest distinct terms a claim needs for `containment` to say anything.
pub const MIN_TERMS: usize = 2;

/// Sorted, so a lookup is a binary search.
const STOPWORDS: [&str; 82] = [
    "a", "about", "am", "an", "and", "are", "as", "at", "be", "been", "being", "but", "by", "can",
    "could", "did", "do", "does", "for", "from", "had", "has", "have", "he", "her", "here", "him",
    "his", "how", "i", "if", "in", "into", "is", "it", "its", "may", "me", "might", "must", "my",
    "no", "nor", "not", "of", "on", "or", "our", "over", "she", "should", "so", "than", "that",
    "the", "their", "them", "then", "there", "these", "they", "this", "those", "to", "under", "us",
    "was", "we", "were", "what", "when", "where", "which", "who", "whom", "whose", "why", "will",
    "with", "would", "you", "your",
];

/// The distinct tokens of a claim.
pub type Tokens = HashSet<String>;

/// Whether `token` is in `matching.STOPWORDS`.
#[must_use]
pub fn is_stopword(token: &str) -> bool {
    STOPWORDS.binary_search(&token).is_ok()
}

/// `tokenize`: lowercase `[a-z0-9]+` runs after NFKD with the combining marks removed (García -> garcia).
#[must_use]
pub fn tokenize(text: &str) -> Vec<String> {
    let lowered = if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.nfkd()
            .filter(|c| canonical_combining_class(*c) == 0)
            .collect::<String>()
            .to_lowercase()
    };
    lowered
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|run| !run.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The distinct tokens of `text`.
#[must_use]
pub fn token_set(text: &str) -> Tokens {
    tokenize(text).into_iter().collect()
}

/// The tokens that are not stop words: the query terms of `match_memories` (`set(tokens) - STOPWORDS`; unlike
/// `terms`, an all-digit token stays).
#[must_use]
pub fn without_stopwords(tokens: &[String]) -> Tokens {
    tokens.iter().filter(|t| !is_stopword(t)).cloned().collect()
}

/// `_terms`: the distinct terms `containment` counts: no all-digit token, no stop word.
#[must_use]
pub fn terms(tokens: &Tokens) -> Tokens {
    tokens
        .iter()
        .filter(|t| !t.bytes().all(|b| b.is_ascii_digit()) && !is_stopword(t))
        .cloned()
        .collect()
}

/// `_containment_of_terms`: the share of `terms` found among `other`; 0.0 under `MIN_TERMS` terms.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "counts of words, far below 2^52"
)]
pub fn containment(terms: &Tokens, other: &Tokens) -> f64 {
    if terms.len() < MIN_TERMS {
        return 0.0;
    }
    terms.iter().filter(|t| other.contains(*t)).count() as f64 / terms.len() as f64
}

#[cfg(test)]
mod tests {
    use super::{STOPWORDS, containment, terms, token_set, tokenize};

    #[test]
    fn stopwords_are_sorted() {
        assert!(STOPWORDS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn tokens_drop_accents_and_punctuation() {
        assert_eq!(
            tokenize("García's v2.1 ñandú"),
            ["garcia", "s", "v2", "1", "nandu"]
        );
        assert_eq!(tokenize("Ａｂｃ ﬁne"), ["abc", "fine"]);
    }

    #[test]
    fn containment_counts_terms_from_the_claim_side() {
        let claim = terms(&token_set("The retries need 3 keys"));
        assert_eq!(claim.len(), 3);
        assert!((containment(&claim, &token_set("retries need keys here")) - 1.0).abs() < 1e-12);
        assert!(containment(&terms(&token_set("only")), &token_set("only")).abs() < 1e-12);
    }
}
