//! Matching memories by shared terms: tokens and terms, and the pairs that may duplicate or refute each other
//! (`memory_cli/memories/matching.py`).

mod pairs;
mod related;
mod tokens;

pub use pairs::{Budget, Pair, PairSearch, STRONG, pairs, pairs_by, refuted_pairs};
pub use related::{POSSIBLE, Related, related_records};
pub(crate) use tokens::flagged_words;
pub use tokens::{
    MIN_TERMS, Tokens, containment, differing_words, is_stopword, terms, token_set, tokenize,
    without_stopwords,
};
