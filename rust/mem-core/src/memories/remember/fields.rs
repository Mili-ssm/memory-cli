//! The pure rules of the options of `mem remember` that go beyond the claim: the end date and the
//! sources (`parser_args.date_arg`, `sightings.normalized_sources`). Each says what Python
//! says for the texts it can vouch for and says so when it cannot, so the command hands the call over.

use crate::memories::sightings::{case_entry, normalized_sources, session_keys, session_like};

/// The sources of the call as stored and the log its outcome makes (`write_memory` for an origin that is not a
/// transcript): `None` when a source is session-like and holds a character outside ASCII, where Python's
/// lower-casing decides what it is.
#[must_use]
pub(super) fn stored_sources(
    sources: &[&str],
    outcome: Option<&str>,
    on: &str,
) -> Option<(Vec<String>, Vec<String>)> {
    if sources
        .iter()
        .any(|source| session_like(source) && !source.is_ascii())
    {
        return None;
    }
    let stored = normalized_sources(sources);
    let log = match outcome {
        Some(outcome) => session_keys(&stored)
            .iter()
            .map(|session| case_entry(on, session, outcome))
            .collect(),
        None => Vec::new(),
    };
    Some((stored, log))
}

#[cfg(test)]
mod tests {
    use super::stored_sources;

    #[test]
    fn sessions_are_normalized_one_per_session_and_an_outcome_makes_a_case_each() {
        let (stored, log) = stored_sources(
            &[
                "a.md",
                "Session  S1",
                "session s1 project 0123456789ab",
                "a.md",
                "session s2",
            ],
            Some("worked"),
            "2026-12-02",
        )
        .expect("ascii");
        assert_eq!(
            stored,
            ["a.md", "session s1 project 0123456789ab", "session s2"]
                .map(String::from)
                .to_vec()
        );
        assert_eq!(
            log,
            [
                "2026-12-02 session s1 worked",
                "2026-12-02 session s2 worked"
            ]
            .map(String::from)
        );
        assert!(stored_sources(&["session \u{e9}1"], None, "2026-12-02").is_none());
    }
}
