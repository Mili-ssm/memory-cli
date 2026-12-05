//! The entries of a memory's `log` and `versions` that the reader keeps (`memories/sightings.py`: `case`,
//! `_version`) and the one-line checks of `memories/model.py` (`valid_short`, `valid_topic`).

use crate::py::{is_space, iso_date, line_count, strip};

const SHORT_LIMIT: usize = 120;
const TRIAGE_REASON_LIMIT: usize = 200;
const TOPIC_LIMIT: usize = 24;
const SHORT_DATE_LEN: usize = 10;
const MAX_SESSION_ID: usize = 200;
const SESSION_PREFIX: &str = "session ";
const OUTCOMES: [&str; 3] = ["worked", "failed", "seen"];

fn one_line(text: &str, limit: usize) -> bool {
    !strip(text).is_empty()
        && text == strip(text)
        && text.chars().count() <= limit
        && line_count(text) == 1
}

/// `valid_short`: one non-blank line of at most 120 characters with no outer whitespace.
#[must_use]
pub fn valid_short(text: &str) -> bool {
    one_line(text, SHORT_LIMIT)
}

/// `valid_triage_reason`: the same, up to 200 characters.
#[must_use]
pub fn valid_triage_reason(text: &str) -> bool {
    one_line(text, TRIAGE_REASON_LIMIT)
}

fn topic_word(word: &str) -> bool {
    let mut bytes = word.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `valid_topic`: one or two `[a-z0-9-]` words (starting with a letter or digit), at most 24 characters, not `other`.
#[must_use]
pub fn valid_topic(text: &str) -> bool {
    text.chars().count() <= TOPIC_LIMIT
        && text != "other"
        && match text.split_once(' ') {
            Some((first, second)) => topic_word(first) && topic_word(second),
            None => topic_word(text),
        }
}

fn ascii_date_shape(text: &str) -> bool {
    text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// Whether a session text is its own normal form: single spaces, lower case, `session <id>` of at most 200
/// characters, no `project` word (`session_key(text) == text`).
fn normal_session(text: &str) -> bool {
    let words: Vec<&str> = text.split(is_space).filter(|w| !w.is_empty()).collect();
    let rest = match text.strip_prefix(SESSION_PREFIX) {
        Some(rest) if !rest.is_empty() => rest,
        _ => return false,
    };
    words.join(" ") == text
        && text.to_lowercase() == text
        && !rest.split(' ').any(|w| w == "project")
        && rest.chars().count() <= MAX_SESSION_ID
}

/// Whether `entry` is a case, `<YYYY-MM-DD> session <id> <outcome>` (`sightings.case` is not None).
#[must_use]
pub fn is_case(entry: &str) -> bool {
    let (Some(date), Some(tail)) = (entry.get(..10), entry.get(11..)) else {
        return false;
    };
    if !ascii_date_shape(date) || entry.as_bytes()[10] != b' ' || iso_date(date).is_err() {
        return false;
    }
    OUTCOMES.iter().any(|outcome| {
        tail.strip_suffix(outcome)
            .and_then(|head| head.strip_suffix(' '))
            .is_some_and(normal_session)
    })
}

/// Whether `entry` is a version, `<YYYY-MM-DD> <short form>` (`sightings._version` is not None).
#[must_use]
pub fn is_version(entry: &str) -> bool {
    let (day, text) = entry.split_once(' ').unwrap_or((entry, ""));
    day.chars().count() == SHORT_DATE_LEN && iso_date(day).is_ok() && valid_short(text)
}

/// The first ten characters, which order the versions.
#[must_use]
pub fn day_key(entry: &str) -> &str {
    entry
        .char_indices()
        .nth(SHORT_DATE_LEN)
        .map_or(entry, |(end, _)| &entry[..end])
}

#[cfg(test)]
mod tests {
    use super::{is_case, is_version, valid_short, valid_topic};

    #[test]
    fn case_needs_a_date_a_normal_session_and_an_outcome() {
        assert!(is_case("2026-12-05 session abc worked"));
        assert!(is_case("2026-12-05 session a b-c seen"));
        assert!(!is_case("2026-12-05 session ABC worked"));
        assert!(!is_case("2026-12-05 session a  b worked"));
        assert!(!is_case("2026-12-05 session a project k worked"));
        assert!(!is_case("2026-12-05 session  failed"));
        assert!(!is_case("2026-13-05 session a worked"));
        assert!(!is_case("2026-12-05 session a lost"));
    }

    #[test]
    fn version_needs_a_date_and_a_short_form() {
        assert!(is_version("2026-12-05 A short form"));
        assert!(!is_version("2026-12-05"));
        assert!(!is_version("2026-12-05  padded"));
    }

    #[test]
    fn one_line_checks() {
        assert!(valid_short("a b"));
        assert!(!valid_short(" a"));
        assert!(valid_topic("api design"));
        assert!(!valid_topic("other"));
        assert!(!valid_topic("-a"));
        assert!(!valid_topic("a b c"));
    }
}
