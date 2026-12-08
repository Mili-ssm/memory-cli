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

/// Words that stay in `differing_words` although they are stop words or would be dropped as such.
const NEGATIONS: [&str; 5] = ["not", "no", "never", "cannot", "without"];

/// The distinct tokens of a claim.
pub type Tokens = HashSet<String>;

/// Whether `token` is in `matching.STOPWORDS`.
#[must_use]
pub fn is_stopword(token: &str) -> bool {
    STOPWORDS.binary_search(&token).is_ok()
}

/// `_claim_words`: `[a-z0-9]+` runs of the case-folded claim, joined by one `.`, `'` or `’` between runs.
fn claim_words(claim: &str) -> HashSet<String> {
    let folded: Vec<char> = caseless::default_case_fold_str(claim).chars().collect();
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let mut found = HashSet::new();
    let mut at = 0;
    while at < folded.len() {
        if !plain(folded[at]) {
            at += 1;
            continue;
        }
        let mut end = at;
        loop {
            while end < folded.len() && plain(folded[end]) {
                end += 1;
            }
            let joined = end + 1 < folded.len()
                && matches!(folded[end], '.' | '\'' | '\u{2019}')
                && plain(folded[end + 1]);
            if !joined {
                break;
            }
            end += 1;
        }
        found.insert(folded[at..end].iter().collect());
        at = end;
    }
    found
}

/// `differing_words`: the words that occur in only one of the two claims, sorted; stop words are left out except
/// negations, digits stay.
#[must_use]
pub fn differing_words(a: &str, b: &str) -> Vec<String> {
    let (words_a, words_b) = (claim_words(a), claim_words(b));
    let mut found: Vec<String> = words_a
        .symmetric_difference(&words_b)
        .filter(|w| NEGATIONS.contains(&w.as_str()) || !is_stopword(w))
        .cloned()
        .collect();
    found.sort();
    found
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
    use super::{STOPWORDS, containment, differing_words, terms, token_set, tokenize};

    #[test]
    fn differing_words_keep_negations_digits_and_joined_words() {
        assert_eq!(
            differing_words(
                "The cache does not retry, v2.1",
                "The cache retries 3 times"
            ),
            ["3", "not", "retries", "retry", "times", "v2.1"]
        );
        assert_eq!(
            differing_words("It is the same", "the same it is"),
            Vec::<String>::new()
        );
        assert_eq!(differing_words("don't", "don"), ["don", "don't"]);
        assert_eq!(differing_words("Straße", "strasse"), Vec::<String>::new());
    }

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
