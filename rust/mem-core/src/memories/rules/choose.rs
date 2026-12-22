//! Which lessons load and the line each one prints (`rules.eligible`, `choose`, `mark_of`, `shown_text`, `line`).

use super::super::model::valid_short;
use super::super::sightings::{got_worse, projects, quarantined, sessions, standing};
use super::super::{Memory, Scope};
use crate::files::code_points;
use crate::py::{is_space, strip};
use std::cmp::Reverse;
use std::collections::HashSet;

pub(super) const RULES_LIMIT: usize = 3200;
const ONE_SIGHTING: usize = 1;
const PROJECT_FIRST: usize = 3;
/// A project lesson loads once this many sessions held it, unless the owner confirmed it.
const MIN_SESSIONS: usize = 2;
pub(crate) const OVER: &str = "over the limit";
pub(super) const PENDING: &str = "awaits triage";
pub(super) const INDEX: &str = "index only";

/// What `choose` decided: the lessons that load, in order, and the others with the reason.
#[derive(Debug, Default)]
pub struct Choice<'a> {
    pub loaded: Vec<&'a Memory>,
    pub left: Vec<(&'a Memory, &'static str)>,
    /// Lessons that would qualify but have no valid short form.
    pub unready: usize,
    /// The same lessons, in the order `choose` met them.
    pub unready_lessons: Vec<&'a Memory>,
}

impl<'a> Choice<'a> {
    /// `got_worse` lessons among the loaded ones.
    #[must_use]
    pub fn worse_loaded(&self) -> usize {
        self.loaded.iter().filter(|m| got_worse(m)).count()
    }

    /// The lessons that would load but did not fit the limit, in order.
    pub fn over_the_limit(&self) -> impl Iterator<Item = &'a Memory> + '_ {
        self.left
            .iter()
            .filter(|(_, why)| *why == OVER)
            .map(|(m, _)| *m)
    }
}

/// Every condition to load except `triage` and `short`.
#[must_use]
pub(crate) fn eligible(m: &Memory, today: &str) -> bool {
    if m.error.is_some() || !m.is_live(today) || m.origin != Some("transcript") {
        return false;
    }
    if standing(m) != Some("established") || quarantined(m) || m.load == Some("no") {
        return false;
    }
    m.scope == Scope::Global || m.owner_confirmed.is_some() || sessions(m).len() >= MIN_SESSIONS
}

type Rank = (
    bool,
    u8,
    Reverse<usize>,
    Reverse<usize>,
    bool,
    Reverse<String>,
    Vec<u32>,
);

fn rank(m: &Memory) -> Rank {
    let weight = match m.weight.unwrap_or("medium") {
        "strong" => 0,
        "light" => 2,
        _ => 1,
    };
    (
        m.owner_confirmed.is_none(),
        weight,
        Reverse(projects(m).len()),
        Reverse(sessions(m).len()),
        m.last_observed.is_none(),
        Reverse(m.last_observed.clone().unwrap_or_default()),
        code_points(&m.handle).collect(),
    )
}

fn sightings_count(m: &Memory) -> usize {
    if m.scope == Scope::Global {
        projects(m).len()
    } else {
        sessions(m).len()
    }
}

/// The mark printed after a lesson: none when the user vouched for it, else the standing with the date last seen.
#[must_use]
pub(super) fn mark_of(m: &Memory) -> String {
    if m.from_repository {
        return "(from repository)".into();
    }
    if m.owner_confirmed.is_some() {
        return String::new();
    }
    let n = sightings_count(m);
    let unit = if m.scope == Scope::Global {
        "project"
    } else {
        "session"
    };
    let mut words = format!("held in {n} {unit}{}", if n == 1 { "" } else { "s" });
    if let Some(seen) = &m.last_observed {
        words.push_str(", last ");
        words.push_str(seen);
    }
    format!("({words})")
}

const HEDGES: [&str; 4] = [
    "this is provisional and seen once",
    "this is provisional",
    "provisional",
    "seen once",
];

/// What `_STALE_TAIL.sub("", text)` keeps: the text before a trailing `; <hedge>` or `, <hedge>` clause (with an
/// optional full stop) and the white space before its separator.
pub(super) fn without_hedge(text: &str) -> &str {
    let mut end = text.trim_end_matches(is_space);
    if let Some(shorter) = end.strip_suffix('.') {
        end = shorter.trim_end_matches(is_space);
    }
    for hedge in HEDGES {
        if let Some(before) = end.strip_suffix(hedge) {
            let before = before.trim_end_matches(is_space);
            if let Some(kept) = before.strip_suffix([';', ',']) {
                return kept.trim_end_matches(is_space);
            }
        }
    }
    text
}

/// The lesson text; a trailing `; seen once` or `; provisional` clause goes when the mark reports several sightings.
#[must_use]
pub(super) fn shown_text<'a>(text: &'a str, m: &Memory) -> std::borrow::Cow<'a, str> {
    if m.owner_confirmed.is_some() || m.from_repository || sightings_count(m) <= ONE_SIGHTING {
        return text.into();
    }
    let cut = without_hedge(text);
    if cut.len() == text.len() || strip(cut).is_empty() {
        return text.into();
    }
    format!("{}.", cut.trim_end_matches([' ', '.'])).into()
}

pub(super) fn entry(text: &str, m: &Memory) -> String {
    let shown = format!("- {}", shown_text(text, m));
    let mark = mark_of(m);
    if mark.is_empty() {
        shown
    } else {
        format!("{shown} {mark}")
    }
}

/// The printed line of a lesson with its short form.
#[must_use]
pub(super) fn line(m: &Memory) -> String {
    entry(m.short.as_deref().unwrap_or(""), m)
}

/// Loads the lessons in order while the limit holds; the rest are left as over the limit.
fn fill<'a>(ranked: Vec<&'a Memory>, out: &mut Choice<'a>) {
    let (mut used, mut full) = (0, false);
    for m in ranked {
        let size = line(m).chars().count() + 1;
        if !full && used + size <= RULES_LIMIT {
            out.loaded.push(m);
            used += size;
        } else {
            full = true; // the order decides: nothing ranked lower jumps ahead of a rule that did not fit
            out.left.push((m, OVER));
        }
    }
}

fn has_short(m: &Memory) -> bool {
    m.short.as_deref().is_some_and(valid_short)
}

/// `choose`: the lessons of both scopes that load, the ones that wait for triage and the ones left out.
#[must_use]
pub fn choose<'a>(project: &'a [Memory], global: &'a [Memory], today: &str) -> Choice<'a> {
    let mut out = Choice::default();
    let globals: Vec<&Memory> = global.iter().filter(|m| eligible(m, today)).collect();
    // ready to load and competing: an index-only global lesson must not hide its twin in the project it came from
    let names: HashSet<&str> = globals
        .iter()
        .filter(|m| m.triage != Some("pending") && has_short(m) && m.load.is_none())
        .map(|m| m.handle.as_str())
        .collect();
    let twin = |m: &Memory| {
        let general = m.general.as_deref().unwrap_or("");
        names.contains(general.strip_prefix("m:").unwrap_or(general))
    };
    let projects = project.iter().filter(|m| eligible(m, today) && !twin(m));
    let mut ready: Vec<&Memory> = Vec::new();
    for m in projects.chain(globals) {
        if m.triage == Some("pending") {
            out.left.push((m, PENDING));
        } else if m.load == Some("index") {
            out.left.push((m, INDEX));
        } else if has_short(m) {
            ready.push(m);
        } else {
            out.unready += 1;
            out.unready_lessons.push(m);
        }
    }
    let (mut ordered, others): (Vec<&Memory>, Vec<&Memory>) =
        ready.into_iter().partition(|m| m.scope == Scope::Project);
    ordered.sort_by_cached_key(|m| rank(m));
    let mut rest = ordered.split_off(PROJECT_FIRST.min(ordered.len()));
    rest.extend(others);
    rest.sort_by_cached_key(|m| rank(m));
    ordered.extend(rest);
    fill(ordered, &mut out);
    out
}
