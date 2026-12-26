//! The pure rules of the options of `mem remember` that go beyond the claim: the end date and the
//! sources (`parser_args.date_arg`, `sightings.normalized_sources`). Each says what Python
//! says for the texts it can vouch for and says so when it cannot, so the command hands the call over.

use crate::memories::sightings::{case_entry, normalized_sources, session_keys};

/// The sources of the call as stored and the log its outcome makes (`write_memory` for an origin that is not a
/// transcript).
#[must_use]
pub(super) fn stored_sources(
    sources: &[&str],
    outcome: Option<&str>,
    on: &str,
) -> (Vec<String>, Vec<String>) {
    let stored = normalized_sources(sources);
    let log = match outcome {
        Some(outcome) => session_keys(&stored)
            .iter()
            .map(|session| case_entry(on, session, outcome))
            .collect(),
        None => Vec::new(),
    };
    (stored, log)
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
        );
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
    }
}
