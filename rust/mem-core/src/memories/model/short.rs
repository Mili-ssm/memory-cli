//! `model.short_problems`: whether a short form is backed by its claim. Says what Python says for the texts it can
//! vouch for and says so when it cannot, so the command hands the call over.

/// `HEDGES` of `model.py`: words that make a claim tentative.
const HEDGES: [&str; 16] = [
    "may",
    "might",
    "can",
    "could",
    "sometimes",
    "often",
    "usually",
    "once",
    "untested",
    "provisional",
    "seems",
    "seemed",
    "likely",
    "probably",
    "consider",
    "perhaps",
];

/// `ABSOLUTES` of `model.py`: words a short form must not add to its claim.
const ABSOLUTES: [&str; 12] = [
    "always",
    "never",
    "must",
    "every",
    "all",
    "only",
    "none",
    "cannot",
    "can't",
    "guarantees",
    "ensures",
    "proves",
];

/// `_words` of `model.py` for ASCII text: the runs of `[a-z']` of the lower-cased text, outer apostrophes cut.
fn words(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !(c.is_ascii_lowercase() || c == '\''))
        .map(|run| run.trim_matches('\''))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether `model.short_problems(claim, short)` is empty. `false` also for a text with a character outside ASCII,
/// where lower-casing and the word class are Python's: the caller hands those over with the refused ones.
#[must_use]
pub(in crate::memories) fn short_is_backed(claim: &str, short: &str) -> bool {
    if !(claim.is_ascii() && short.is_ascii()) {
        return false;
    }
    let (claim_words, short_words) = (words(claim), words(short));
    let hedged = |list: &[String]| list.iter().any(|w| HEDGES.contains(&w.as_str()));
    let lower = short.to_ascii_lowercase();
    let keeps_the_hedge = !hedged(&claim_words) || hedged(&short_words);
    let adds_an_absolute = short_words
        .iter()
        .any(|w| ABSOLUTES.contains(&w.as_str()) && !claim_words.contains(w));
    let holds_a_link = ["http://", "https://", "www."]
        .iter()
        .any(|link| lower.contains(link));
    let names_the_owner = short_words
        .iter()
        .any(|w| matches!(w.as_str(), "owner" | "owner's" | "owners"));
    keeps_the_hedge && !adds_an_absolute && !holds_a_link && !names_the_owner
}

#[cfg(test)]
mod tests {
    use super::short_is_backed;

    #[test]
    fn a_short_form_must_not_be_stronger_than_its_claim() {
        assert!(short_is_backed("It may help", "It may help"));
        assert!(short_is_backed("Always do it", "Always do it"));
        assert!(!short_is_backed("It may help", "It helps"));
        assert!(!short_is_backed("It helps", "It always helps"));
        assert!(!short_is_backed("It helps", "See HTTPS://a.b"));
        assert!(!short_is_backed("It helps", "The owner's view"));
        assert!(!short_is_backed("Caf\u{e9} helps", "Caf\u{e9} helps"));
    }
}
