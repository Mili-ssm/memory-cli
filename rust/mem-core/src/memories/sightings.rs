//! The entries of a memory's `log` and `versions` that the reader keeps (`memories/sightings.py`: `case`,
//! `_version`), and the standing its sources give it (`sighting`, `edge`, `sessions`, `projects`, `standing`).

use super::model::valid_short;
use super::{MANUAL, Memory, Scope};
use crate::py::dates::iso_date;
use crate::py::squash;
use crate::yaml::Value;
use std::collections::HashSet;

mod edges;

pub(super) use edges::{Place, edge_entries};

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
    let rest = match text.strip_prefix(SESSION_PREFIX) {
        Some(rest) if !rest.is_empty() => rest,
        _ => return false,
    };
    squash(text) == text
        && text.to_lowercase() == text
        && !rest.split(' ').any(|w| w == "project")
        && rest.chars().count() <= MAX_SESSION_ID
}

/// A case of the log: `<YYYY-MM-DD> session <id> <outcome>` (`sightings.Case`).
pub(crate) struct Case<'a> {
    pub(crate) on: String,
    pub(crate) session: &'a str,
    pub(crate) outcome: &'a str,
}

/// `sightings.case`: the case of a log entry, else `None`.
pub(crate) fn case_of(entry: &str) -> Option<Case<'_>> {
    let (Some(date), Some(tail)) = (entry.get(..10), entry.get(11..)) else {
        return None;
    };
    if !ascii_date_shape(date) || entry.as_bytes()[10] != b' ' {
        return None;
    }
    let on = iso_date(date).ok()?;
    OUTCOMES.iter().find_map(|outcome| {
        let session = tail
            .strip_suffix(*outcome)
            .and_then(|head| head.strip_suffix(' '))
            .filter(|head| normal_session(head))?;
        Some(Case {
            on: on.clone(),
            session,
            outcome,
        })
    })
}

/// Whether `entry` is a case (`sightings.case` is not None).
#[must_use]
pub(super) fn is_case(entry: &str) -> bool {
    case_of(entry).is_some()
}

/// `sightings._version`: (date, short form) of a version entry `<YYYY-MM-DD> <short form>`, else `None`.
pub(super) fn version(entry: &str) -> Option<(String, &str)> {
    let (day, text) = entry.split_once(' ').unwrap_or((entry, ""));
    (day.chars().count() == SHORT_DATE_LEN && valid_short(text))
        .then(|| iso_date(day).ok())
        .flatten()
        .map(|on| (on, text))
}

/// Whether `entry` is a version (`sightings._version` is not None).
#[must_use]
pub(super) fn is_version(entry: &str) -> bool {
    version(entry).is_some()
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
    squash(source).to_lowercase()
}

fn project_key(text: &str) -> bool {
    text.len() == PROJECT_KEY_LEN && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `sighting`: ("session <id>", project key) of a sighting entry, normalized, else `None`. A text after `project`
/// that is not a 12-hex key makes the entry no sighting.
pub(super) fn sighting(source: &str) -> Option<(String, Option<String>)> {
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

/// `session_key`: the normalized `session <id>` part of a session source (the project left out), else `None`.
pub(crate) fn session_key(source: &str) -> Option<String> {
    sighting(source).map(|(session, _)| session)
}

/// `sighting_entry`: the entry of a sighting as it is stored.
pub(crate) fn sighting_entry(session: &str, key: Option<&str>) -> String {
    key.map_or_else(
        || session.to_owned(),
        |key| format!("{session} project {key}"),
    )
}

/// Whether a source reads as a session entry once its white space is collapsed and its letters lower-cased: the
/// sources `normalized_sources` and `session_keys` treat apart from a plain text.
pub(super) fn session_like(source: &str) -> bool {
    normalized(source).starts_with(SESSION_PREFIX)
}

/// `normalized_sources`: session entries in their normal form, one per session (the first one with a project when
/// several occur), other sources unchanged, order kept and repeats dropped.
pub(super) fn normalized_sources(sources: &[&str]) -> Vec<String> {
    let parsed: Vec<_> = sources.iter().map(|s| (*s, sighting(s))).collect();
    let mut first_key: Vec<(&str, &str)> = Vec::new();
    for (session, key) in parsed.iter().filter_map(|(_, found)| found.as_ref()) {
        if let Some(key) = key
            && !first_key.iter().any(|(known, _)| known == session)
        {
            first_key.push((session, key));
        }
    }
    let mut out: Vec<String> = Vec::new();
    for (source, found) in &parsed {
        let entry = match found {
            None => (*source).to_owned(),
            Some((session, key)) => {
                let first = first_key.iter().find(|(known, _)| known == session);
                if first.is_some_and(|(_, first)| Some(*first) != key.as_deref()) {
                    continue;
                }
                sighting_entry(session, key.as_deref())
            }
        };
        if !out.contains(&entry) {
            out.push(entry);
        }
    }
    out
}

/// The distinct `session_key`s of `sources`, in order.
pub(super) fn session_keys(sources: &[String]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for (session, _) in sources.iter().filter_map(|s| sighting(s)) {
        if !keys.contains(&session) {
            keys.push(session);
        }
    }
    keys
}

/// `case_entry`: `<YYYY-MM-DD> <session> <outcome>`.
pub(super) fn case_entry(on: &str, session: &str, outcome: &str) -> String {
    format!("{on} {session} {outcome}")
}

/// `counted`: whether the sighting entry adds nothing: its session is counted and either it names no project or
/// the session already carries one.
pub(crate) fn counted(memory: &Memory, source: &str) -> bool {
    let Some((session, key)) = sighting(source) else {
        return false;
    };
    if !sessions(memory).contains(&session) {
        return false;
    }
    key.is_none()
        || memory
            .sources
            .iter()
            .filter_map(|held| sighting(held))
            .any(|(held, project)| held == session && project.is_some())
}

/// `has_case`: whether a case of session `key` with `outcome` adds nothing: the session has an entry with that
/// outcome, or the outcome is `seen` and the session has any entry.
pub(crate) fn has_case(memory: &Memory, key: &str, outcome: &str) -> bool {
    let mut mine = memory
        .log
        .iter()
        .filter_map(|entry| case_of(entry))
        .filter(|found| found.session == key)
        .map(|found| found.outcome)
        .peekable();
    if outcome == "seen" && mine.peek().is_some() {
        return true;
    }
    mine.any(|held| held == outcome)
}

/// `_log_with`: the log after adding the case of session `key`, or `None` when it adds nothing.
pub(super) fn log_with(memory: &Memory, key: &str, on: &str, outcome: &str) -> Option<Vec<String>> {
    if has_case(memory, key, outcome) {
        return None;
    }
    let mut log = memory.log.clone();
    log.push(case_entry(on, key, outcome));
    Some(log)
}

/// `edge`: (child key, ancestor key) of a `project <key> under <key>` entry.
fn edge(source: &str) -> Option<(String, String)> {
    let text = normalized(source);
    let rest = text.strip_prefix("project ")?;
    let (child, ancestor) = rest.split_once(" under ")?;
    (project_key(child) && project_key(ancestor)).then(|| (child.to_owned(), ancestor.to_owned()))
}

/// `sessions`: the distinct sessions of `sources` as normalized keys, in order.
pub(crate) fn sessions(memory: &Memory) -> Vec<String> {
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
pub(crate) fn projects(memory: &Memory) -> Vec<String> {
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
    let enough = if memory.scope == Scope::Global {
        projects(memory).len() >= GLOBAL_MIN_PROJECTS
            && (weight != "strong" || sessions(memory).len() >= sightings_needed("strong"))
    } else {
        sessions(memory).len() >= sightings_needed(weight)
    };
    Some(if enough { "established" } else { "unconfirmed" })
}

/// `standing_changes`: the frontmatter changes that follow from the standing of `after` (a transcript record), in
/// Python's order: its end date (left alone when `after` carries the manual mark; an unconfirmed record gets
/// `unconfirmed_end`, the `unconfirmed` lifetime from today), and the release of a global record the first time it
/// is established, awaiting triage unless the owner confirmed it (that confirmation is the triage). `before` is the
/// record as it is stored.
pub(super) fn standing_changes(
    before: &Memory,
    after: &Memory,
    today: &str,
    unconfirmed_end: Option<&str>,
) -> Vec<(String, Option<Value>)> {
    let established = standing(after) == Some("established");
    let date = |day: &str| Some(Value::Date(day.to_owned()));
    let mut changes = Vec::new();
    if after.valid_until_set != Some(MANUAL) {
        let end = if established {
            None
        } else {
            unconfirmed_end.and_then(date)
        };
        changes.push(("valid_until".to_owned(), end));
    }
    if after.scope == Scope::Global && established {
        if before.released.is_none() {
            changes.push(("released".to_owned(), date(today)));
            if after.owner_confirmed.is_none() && after.weight.unwrap_or("medium") == "strong" {
                changes.push(("triage".to_owned(), Some(Value::Str("pending".to_owned()))));
            }
        }
        if after.owner_confirmed.is_some() {
            changes.push(("triage".to_owned(), None));
        }
    }
    changes
}

/// `quarantined`: a global record not yet established.
#[must_use]
pub(crate) fn quarantined(memory: &Memory) -> bool {
    memory.scope == Scope::Global && standing(memory) == Some("unconfirmed")
}

/// The tally of one version: the cases it was current for.
pub(super) struct Tally {
    pub(super) since: String,
    pub(super) text: String,
    pub(super) worked: usize,
    pub(super) failed: usize,
}

impl Tally {
    fn balance(&self) -> isize {
        self.worked.cast_signed() - self.failed.cast_signed()
    }
}

const FAILED_TO_LIST: usize = 2;

/// `version_list` as (date, text): the versions in file order (the loader sorted them); a lesson written before
/// versions existed reads as one version dated `released`, or `created`, when its short form is not empty.
pub(super) fn version_list(memory: &Memory) -> Vec<(String, String)> {
    let found: Vec<(String, String)> = memory
        .versions
        .iter()
        .filter_map(|v| version(v).map(|(on, text)| (on, text.to_owned())))
        .collect();
    if !found.is_empty() {
        return found;
    }
    match (
        &memory.short,
        memory.released.as_ref().or(memory.created.as_ref()),
    ) {
        (Some(short), Some(on)) if !short.is_empty() => vec![(on.clone(), short.clone())],
        _ => Vec::new(),
    }
}

/// `merged_versions`: the versions of a merged lesson: both records' versions (implicit ones included), one per
/// day with the kept record's text winning, and the kept record's short form last, because that is the text that
/// loads.
pub(super) fn merged_versions(keep: &Memory, drop: &Memory, today: &str) -> Vec<String> {
    let mut by_day: Vec<(String, String)> = Vec::new();
    for (on, text) in version_list(keep).into_iter().chain(version_list(drop)) {
        if !by_day.iter().any(|(day, _)| *day == on) {
            by_day.push((on, text));
        }
    }
    by_day.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(short) = keep.short.as_deref().filter(|short| !short.is_empty())
        && by_day.last().is_none_or(|(_, text)| text != short)
    {
        by_day.retain(|(on, _)| on != today);
        by_day.push((today.to_owned(), short.to_owned()));
    }
    by_day
        .into_iter()
        .map(|(on, text)| format!("{on} {text}"))
        .collect()
}

/// The earliest case of a (session, outcome): its day and its entry.
type Earliest<'a> = ((&'a str, &'a str), (String, &'a String));

/// `merged_log`: the log of a merged lesson by date: one entry per (session, outcome), the earlier day kept, and
/// a `seen` entry only for a session with no other entry. An entry that is not a case is kept once, as it is.
pub(super) fn merged_log(keep: &Memory, drop: &Memory) -> Vec<String> {
    let mut entries: Vec<&String> = Vec::new();
    for entry in keep.log.iter().chain(&drop.log) {
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    // (session, outcome) -> (day, entry) of the earliest case
    let mut earliest: Vec<Earliest> = Vec::new();
    for entry in &entries {
        let Some(found) = case_of(entry) else {
            continue;
        };
        let key = (found.session, found.outcome);
        match earliest.iter_mut().find(|(held, _)| *held == key) {
            Some((_, (day, kept))) => {
                if found.on < *day {
                    (*day, *kept) = (found.on, entry);
                }
            }
            None => earliest.push((key, (found.on, entry))),
        }
    }
    let cased: HashSet<&str> = earliest
        .iter()
        .filter(|((_, outcome), _)| *outcome != "seen")
        .map(|((session, _), _)| *session)
        .collect();
    let chosen: HashSet<&String> = earliest
        .iter()
        .filter(|((session, outcome), _)| *outcome != "seen" || !cased.contains(session))
        .map(|(_, (_, entry))| *entry)
        .collect();
    let mut result: Vec<String> = entries
        .into_iter()
        .filter(|entry| case_of(entry).is_none() || chosen.contains(entry))
        .cloned()
        .collect();
    result.sort_by(|a, b| day_key(a).cmp(day_key(b)));
    result
}

/// `tallies`: one per version; a case counts for the last version dated earlier than the case.
pub(super) fn tallies(memory: &Memory) -> Vec<Tally> {
    let mut found: Vec<Tally> = version_list(memory)
        .into_iter()
        .map(|(since, text)| Tally {
            since,
            text,
            worked: 0,
            failed: 0,
        })
        .collect();
    for case in memory.log.iter().filter_map(|e| case_of(e)) {
        if case.outcome == "seen" {
            continue;
        }
        if let Some(owner) = found.iter_mut().rev().find(|t| t.since < case.on) {
            if case.outcome == "failed" {
                owner.failed += 1;
            } else {
                owner.worked += 1;
            }
        }
    }
    found
}

/// `reword_note`: what the automatic rewording did to this lesson, for the owner's queue; empty when it did nothing
/// that still applies.
pub(super) fn reword_note(memory: &Memory) -> String {
    let versions = version_list(memory);
    let last = versions.last().map(|(on, _)| on);
    if let Some(on) = &memory.reworded {
        return if Some(on) == last {
            format!("the automatic rewording of {on} got worse too")
        } else {
            format!("an automatic rewording was made on {on}; this wording is the owner's")
        };
    }
    match &memory.reword_failed {
        Some(on) if Some(on) == last => "an automatic rewording could not be written".to_owned(),
        _ => String::new(),
    }
}

/// `mark_words`: how the current version fares when it failed at least once, else nothing.
pub(crate) fn mark_words(memory: &Memory) -> String {
    let found = tallies(memory);
    match found.last() {
        Some(current) if current.failed > 0 => format!(
            "version {}: worked {}, failed {}",
            found.len(),
            current.worked,
            current.failed
        ),
        _ => String::new(),
    }
}

/// `got_worse`: the current version failed at least twice since `reviewed`, and failed more than it worked or
/// stands below the version before it.
#[must_use]
pub(crate) fn got_worse(memory: &Memory) -> bool {
    let found = tallies(memory);
    let Some(current) = found.last() else {
        return false;
    };
    let previous = found.len().checked_sub(2).map(|i| &found[i]);
    let recent = memory
        .log
        .iter()
        .filter_map(|e| case_of(e))
        .filter(|c| {
            c.outcome == "failed"
                && memory.reviewed.as_ref().is_none_or(|since| c.on > *since)
                && c.on > current.since
        })
        .count();
    recent >= FAILED_TO_LIST
        && (current.failed > current.worked
            || previous.is_some_and(|p| current.balance() < p.balance()))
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

#[cfg(test)]
mod standing_tests {
    use super::{Memory, standing_changes};
    use crate::memories::Scope;
    use crate::yaml::Value;

    fn transcript(scope: Scope) -> Memory {
        let mut memory = Memory::base(scope, "m");
        memory.origin = Some("transcript");
        memory.sources = vec!["session s1".to_owned()];
        memory
    }

    fn keys(changes: &[(String, Option<Value>)]) -> Vec<&str> {
        changes.iter().map(|(key, _)| key.as_str()).collect()
    }

    #[test]
    fn the_owner_confirmation_clears_the_end_and_releases_a_global_record_without_triage() {
        let before = transcript(Scope::Global);
        let after = Memory {
            owner_confirmed: Some("2026-12-06".to_owned()),
            ..before.clone()
        };
        let changes = standing_changes(&before, &after, "2026-12-06", Some("2027-01-05"));
        assert_eq!(keys(&changes), ["valid_until", "released", "triage"]);
        assert_eq!(changes[0].1, None);
        assert_eq!(changes[2].1, None);
    }

    #[test]
    fn an_unconfirmed_record_gets_the_unconfirmed_end_and_a_manual_end_is_left_alone() {
        let before = transcript(Scope::Project);
        let changes = standing_changes(&before, &before, "2026-12-06", Some("2027-01-05"));
        assert_eq!(
            changes,
            [(
                "valid_until".to_owned(),
                Some(Value::Date("2027-01-05".to_owned()))
            )]
        );
        let manual = Memory {
            valid_until_set: Some(super::MANUAL),
            ..before.clone()
        };
        assert_eq!(
            standing_changes(&before, &manual, "2026-12-06", None).len(),
            0
        );
    }
}

#[cfg(test)]
mod merge_tests {
    use super::{Memory, merged_log, merged_versions};
    use crate::memories::Scope;

    fn memory() -> Memory {
        Memory::base(Scope::Project, "m")
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_merged_log_keeps_the_earlier_case_and_drops_a_seen_of_a_cased_session() {
        let (mut keep, mut drop) = (memory(), memory());
        keep.log = strings(&[
            "2026-12-05 session s1 worked",
            "2026-12-04 session s2 seen",
            "free text",
        ]);
        drop.log = strings(&[
            "2026-12-01 session s1 worked",
            "2026-12-02 session s2 worked",
            "2026-12-03 session s4 seen",
            "free text",
        ]);
        assert_eq!(
            merged_log(&keep, &drop),
            [
                "2026-12-01 session s1 worked",
                "2026-12-02 session s2 worked",
                "2026-12-03 session s4 seen",
                "free text",
            ]
        );
    }

    #[test]
    fn merged_versions_keep_one_per_day_and_end_with_the_kept_short_form() {
        let (mut keep, mut drop) = (memory(), memory());
        keep.short = Some("Small commits".to_owned());
        keep.versions = strings(&["2026-11-01 Tiny commits"]);
        drop.versions = strings(&["2026-11-01 Other tiny", "2026-11-05 Short commits"]);
        assert_eq!(
            merged_versions(&keep, &drop, "2026-12-06"),
            [
                "2026-11-01 Tiny commits",
                "2026-11-05 Short commits",
                "2026-12-06 Small commits",
            ]
        );
    }
}
