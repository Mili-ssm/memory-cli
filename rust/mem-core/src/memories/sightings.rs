//! The entries of a memory's `log` and `versions` that the reader keeps (`memories/sightings.py`: `case`,
//! `_version`), and the standing its sources give it (`sighting`, `edge`, `sessions`, `projects`, `standing`).

use super::Memory;
use super::model::valid_short;
use crate::py::{is_space, iso_date};
use std::collections::HashSet;

const SHORT_DATE_LEN: usize = 10;
const MAX_SESSION_ID: usize = 200;
const SESSION_PREFIX: &str = "session ";
const OUTCOMES: [&str; 3] = ["worked", "failed", "seen"];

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
pub(super) fn is_case(entry: &str) -> bool {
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
pub(super) fn is_version(entry: &str) -> bool {
    let (day, text) = entry.split_once(' ').unwrap_or((entry, ""));
    day.chars().count() == SHORT_DATE_LEN && iso_date(day).is_ok() && valid_short(text)
}

/// The first ten characters, which order the versions.
#[must_use]
pub(super) fn day_key(entry: &str) -> &str {
    entry
        .char_indices()
        .nth(SHORT_DATE_LEN)
        .map_or(entry, |(end, _)| &entry[..end])
}

const PROJECT_KEY_LEN: usize = 12;
const GLOBAL_MIN_PROJECTS: usize = 2;

/// `" ".join(source.split()).lower()`.
fn normalized(source: &str) -> String {
    source
        .split(is_space)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn project_key(text: &str) -> bool {
    text.len() == PROJECT_KEY_LEN && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `sighting`: ("session <id>", project key) of a sighting entry, normalized, else `None`. A text after `project`
/// that is not a 12-hex key makes the entry no sighting.
fn sighting(source: &str) -> Option<(String, Option<String>)> {
    let text = normalized(source);
    if !text.starts_with(SESSION_PREFIX) || text.len() == SESSION_PREFIX.len() {
        return None;
    }
    // `(session \S.*?) project (\S+)` over a text whose only whitespace is single spaces: the key is the last word.
    let keyed = text.rsplit_once(' ').and_then(|(head, key)| {
        let id = head.strip_suffix(" project")?;
        (id.len() > SESSION_PREFIX.len() && id.starts_with(SESSION_PREFIX)).then_some((id, key))
    });
    let (text, key) = match keyed {
        Some((id, key)) if project_key(key) => (id.to_owned(), Some(key.to_owned())),
        Some(_) => return None,
        None if text[SESSION_PREFIX.len()..]
            .split(' ')
            .any(|w| w == "project") =>
        {
            return None;
        }
        None => (text, None),
    };
    (text.chars().count() - SESSION_PREFIX.len() <= MAX_SESSION_ID).then_some((text, key))
}

/// `edge`: (child key, ancestor key) of a `project <key> under <key>` entry.
fn edge(source: &str) -> Option<(String, String)> {
    let text = normalized(source);
    let rest = text.strip_prefix("project ")?;
    let (child, ancestor) = rest.split_once(" under ")?;
    (project_key(child) && project_key(ancestor)).then(|| (child.to_owned(), ancestor.to_owned()))
}

/// `sessions`: the distinct sessions of `sources` as normalized keys, in order.
fn sessions(memory: &Memory) -> Vec<String> {
    let mut seen = HashSet::new();
    memory
        .sources
        .iter()
        .filter_map(|s| sighting(s))
        .map(|(session, _)| session)
        .filter(|session| seen.insert(session.clone()))
        .collect()
}

/// `projects`: the distinct project keys of the sighting entries, one per session (its first keyed entry), a key
/// that an edge entry names as the ancestor of another key present left out.
fn projects(memory: &Memory) -> Vec<String> {
    let mut first: Vec<(String, String)> = Vec::new();
    for (session, key) in memory.sources.iter().filter_map(|s| sighting(s)) {
        if let Some(key) = key
            && !first.iter().any(|(s, _)| *s == session)
        {
            first.push((session, key));
        }
    }
    let mut keys: Vec<String> = Vec::new();
    for (_, key) in first {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let ancestors: HashSet<String> = memory
        .sources
        .iter()
        .filter_map(|s| edge(s))
        .filter(|(child, ancestor)| keys.contains(child) && ancestor != child)
        .map(|(_, ancestor)| ancestor)
        .collect();
    keys.retain(|k| !ancestors.contains(k));
    keys
}

const fn sightings_needed(weight: &str) -> usize {
    match weight.as_bytes() {
        b"light" => 1,
        b"strong" => 3,
        _ => 2,
    }
}

/// `standing`: `None` unless the memory comes from a transcript; then `established` once the owner confirmed it or
/// enough distinct sessions show it (by its weight), else `unconfirmed`. A global record also needs two projects.
#[must_use]
pub fn standing(memory: &Memory) -> Option<&'static str> {
    if memory.origin != Some("transcript") {
        return None;
    }
    if memory.owner_confirmed.is_some() {
        return Some("established");
    }
    let weight = memory.weight.unwrap_or("medium");
    let enough = if memory.scope == "global" {
        projects(memory).len() >= GLOBAL_MIN_PROJECTS
            && (weight != "strong" || sessions(memory).len() >= sightings_needed("strong"))
    } else {
        sessions(memory).len() >= sightings_needed(weight)
    };
    Some(if enough { "established" } else { "unconfirmed" })
}

#[cfg(test)]
mod tests {
    use super::{edge, is_case, is_version, sighting};

    #[test]
    fn sightings_read_a_session_with_an_optional_project() {
        let key = "0123456789ab";
        assert_eq!(sighting("Session  S1 "), Some(("session s1".into(), None)));
        assert_eq!(
            sighting(&format!("session s2 project {key}")),
            Some(("session s2".into(), Some(key.into())))
        );
        assert_eq!(sighting("session s2 project nothex"), None);
        assert_eq!(sighting("session project k"), None);
        assert_eq!(sighting("session a project"), None);
        assert_eq!(sighting("other"), None);
        assert!(edge(&format!("project {key} under {key}")).is_some());
        assert!(edge("project a under b").is_none());
    }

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
}
