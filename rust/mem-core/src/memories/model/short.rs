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

/// `_words` of `model.py`: the runs of `[a-z']` of the lower-cased text (a typographic apostrophe reads as the plain
/// one), outer apostrophes cut.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace(['\u{2018}', '\u{2019}'], "'")
        .split(|c: char| !(c.is_ascii_lowercase() || c == '\''))
        .map(|run| run.trim_matches('\''))
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// [`short_problems`] for ASCII texts only; `None` for a text with a character outside ASCII: the commands that
/// compare bytes with Python hand those over.
#[must_use]
pub(in crate::memories) fn ascii_short_problems(claim: &str, short: &str) -> Option<Vec<String>> {
    (claim.is_ascii() && short.is_ascii()).then(|| short_problems(claim, short))
}

/// `model.short_problems(claim, short)`: the reasons the short form is stronger than its claim, in Python's order.
#[must_use]
pub(crate) fn short_problems(claim: &str, short: &str) -> Vec<String> {
    let (claim_words, short_words) = (words(claim), words(short));
    let hedged = |list: &[String]| list.iter().any(|w| HEDGES.contains(&w.as_str()));
    let mut out = Vec::new();
    if hedged(&claim_words) && !hedged(&short_words) {
        out.push("the claim is hedged and the short form is not".to_owned());
    }
    let mut seen: Vec<&String> = Vec::new();
    for word in &short_words {
        if ABSOLUTES.contains(&word.as_str())
            && !claim_words.contains(word)
            && !seen.contains(&word)
        {
            seen.push(word);
            out.push(format!(
                "the short form says \"{word}\" and the claim does not"
            ));
        }
    }
    // `re.IGNORECASE` also takes a long s for an s
    let lower = short.to_ascii_lowercase().replace('\u{17f}', "s");
    if ["http://", "https://", "www."]
        .iter()
        .any(|link| lower.contains(link))
    {
        out.push("the short form holds a link".to_owned());
    }
    if short_words
        .iter()
        .any(|w| matches!(w.as_str(), "owner" | "owner's" | "owners"))
    {
        out.push("the short form says \"owner\": say \"the user\"".to_owned());
    }
    out
}

/// `_check_short_claim`'s refusal of a short form the owner did not read, as Python words it (without `mem: `).
#[must_use]
pub(in crate::memories) fn short_refusal(reasons: &[String]) -> String {
    format!(
        "the short form is refused: {}. Reword it, or pass --user-read if the owner read this text.",
        reasons.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::{ascii_short_problems, short_refusal};

    fn problems(claim: &str, short: &str) -> Option<Vec<String>> {
        ascii_short_problems(claim, short)
    }

    #[test]
    fn a_short_form_must_not_be_stronger_than_its_claim() {
        assert_eq!(problems("It may help", "It may help"), Some(vec![]));
        assert_eq!(problems("Always do it", "Always do it"), Some(vec![]));
        assert_eq!(
            problems("It may help", "It helps"),
            Some(vec![
                "the claim is hedged and the short form is not".to_owned()
            ])
        );
        assert_eq!(
            problems("It helps", "It always helps always"),
            Some(vec![
                "the short form says \"always\" and the claim does not".to_owned()
            ])
        );
        assert_eq!(
            problems("It helps", "See HTTPS://a.b"),
            Some(vec!["the short form holds a link".to_owned()])
        );
        assert_eq!(
            problems("It helps", "The owner's view, always www.x"),
            Some(vec![
                "the short form says \"always\" and the claim does not".to_owned(),
                "the short form holds a link".to_owned(),
                "the short form says \"owner\": say \"the user\"".to_owned(),
            ])
        );
        assert_eq!(problems("Caf\u{e9} helps", "Caf\u{e9} helps"), None);
    }

    #[test]
    fn the_refusal_joins_the_reasons() {
        let reasons = ["a".to_owned(), "b".to_owned()];
        assert_eq!(
            short_refusal(&reasons),
            "the short form is refused: a; b. Reword it, or pass --user-read if the owner read this text."
        );
    }
}
