//! The decision items of one folder's curation queue and the counts behind "Curation due"
//! (`commands/curate.py`: `Decisions`, `_decisions`, `_changed_since`).
//!
//! Not ported: the "no short form" kind (it needs the corroborate fill rules; Python leaves it out without
//! `attempts`), and local time: a file's day is read in UTC, where Python reads it in the local zone.

use super::matching::{self, Budget};
use super::{Memory, sightings};
use crate::py::epoch_days;
use std::collections::{BTreeMap, HashSet};
use std::time::UNIX_EPOCH;

const STALE_DAYS: i64 = 90;
const FREQUENT: u32 = 3;
const STANDING_KINDS: [&str; 3] = ["constraint", "decision", "state"];
const DATE_MIN: &str = "0001-01-01";
const DATE_MAX: &str = "9999-12-31";

/// The label of each kind of decision item, in the order the session-start line lists them.
pub const LABELS: [(&str, &str); 7] = [
    ("refuted", "refuted again"),
    ("pair", "same or opposite"),
    ("state", "newer state"),
    ("seen", "seen often"),
    ("stale", "not confirmed in 90 days"),
    ("nofill", "no short form"),
    ("moved", "moved, not reviewed"),
];

fn label(name: &str) -> &'static str {
    LABELS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or("", |(_, label)| label)
}

type Couple<'a> = (&'a Memory, &'a Memory);

/// The decision items of one folder (`Decisions`).
#[derive(Debug)]
pub struct Decisions<'a> {
    pub refuted: Vec<Couple<'a>>,
    pub same: Vec<Couple<'a>>,
    pub state: Vec<Couple<'a>>,
    pub seen: Vec<&'a Memory>,
    pub stale: Vec<&'a Memory>,
    pub moved: Vec<&'a Memory>,
    pub pairs_checked: bool,
}

impl Decisions<'_> {
    /// Each item's key with the label of its part; a key that occurs twice is one item.
    #[must_use]
    pub fn keys(&self) -> BTreeMap<String, &'static str> {
        let mut found = BTreeMap::new();
        for (a, r) in &self.refuted {
            found.insert(
                format!("refuted:{}|{}", a.handle, r.handle),
                label("refuted"),
            );
        }
        for (a, b) in &self.same {
            let mut both = [a.handle.as_str(), b.handle.as_str()];
            both.sort_by(|x, y| crate::files::code_points(x).cmp(crate::files::code_points(y)));
            found.insert(format!("pair:{}|{}", both[0], both[1]), label("pair"));
        }
        for (old, new) in &self.state {
            found.insert(
                format!("state:{}|{}", old.handle, new.handle),
                label("state"),
            );
        }
        for (name, items) in [
            ("seen", &self.seen),
            ("stale", &self.stale),
            ("moved", &self.moved),
        ] {
            for m in items {
                found.insert(format!("{name}:{}", m.handle), label(name));
            }
        }
        found
    }

    /// The items by label that are not among the `known` keys: the "Curation due" counts.
    #[must_use]
    pub fn counts(&self, known: &HashSet<String>) -> BTreeMap<&'static str, usize> {
        let mut due = BTreeMap::new();
        for (key, label) in self.keys() {
            if !known.contains(&key) {
                *due.entry(label).or_insert(0) += 1;
            }
        }
        due
    }
}

/// What `decisions` takes besides the memories: `since` limits the pair kinds to pairs with a memory changed since
/// then, `budget` is spent by those comparisons.
#[derive(Default)]
pub struct Options<'a> {
    pub since: Option<&'a str>,
    pub budget: Option<&'a mut Budget>,
}

fn date_or<'a>(date: Option<&'a String>, default: &'a str) -> &'a str {
    date.map_or(default, String::as_str)
}

/// The day a file was last written, UTC, as days since the epoch.
fn written_day(memory: &Memory) -> Option<i64> {
    let modified = std::fs::metadata(memory.path.as_ref()?)
        .ok()?
        .modified()
        .ok()?;
    let seconds = match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).ok()?,
        Err(before) => -i64::try_from(before.duration().as_secs()).ok()?,
    };
    // A fraction of a second before the epoch rounds down to the previous day, as `fromtimestamp` does.
    let nanos_before = modified.duration_since(UNIX_EPOCH).is_err()
        && modified
            .duration_since(UNIX_EPOCH)
            .err()
            .is_some_and(|e| e.duration().subsec_nanos() > 0);
    Some((seconds - i64::from(nanos_before)).div_euclid(86_400))
}

/// `_changed_since`: handles of the memories changed on or after `since`, newest change first: created then, or
/// its file written then, or no `created`, or the file cannot be read.
fn changed_since(live: &[&Memory], since: &str) -> Vec<String> {
    let since_day = epoch_days(since).unwrap_or(0);
    let max_day = epoch_days(DATE_MAX).unwrap_or(0);
    let mut found: Vec<(i64, &str)> = Vec::new();
    for m in live {
        let written = written_day(m);
        let created = m.created.as_deref().and_then(epoch_days);
        if let (Some(created), Some(written)) = (created, written) {
            if created < since_day && written < since_day {
                continue;
            }
            found.push((created.max(written), &m.handle));
        } else {
            found.push((max_day, &m.handle));
        }
    }
    found.sort_by(|(day_a, a), (day_b, b)| {
        day_b
            .cmp(day_a)
            .then_with(|| crate::files::code_points(a).cmp(crate::files::code_points(b)))
    });
    found.into_iter().map(|(_, h)| h.to_owned()).collect()
}

fn observed_often(memory: &Memory) -> bool {
    let digits = memory.observed.as_str();
    !digits.starts_with('-')
        && (digits.len() > 1 || digits.parse::<u32>().is_ok_and(|n| n >= FREQUENT))
}

fn stale<'a>(live: &[&'a Memory], today: &str, unconfirmed: &HashSet<&str>) -> Vec<&'a Memory> {
    let cutoff = epoch_days(today).unwrap_or(0) - STALE_DAYS;
    live.iter()
        .copied()
        .filter(|m| {
            let Some(created) = m.created.as_deref() else {
                return false;
            };
            let seen = date_or(m.last_observed.as_ref(), created).max(created);
            !STANDING_KINDS.contains(&m.kind)
                && !unconfirmed.contains(m.handle.as_str())
                && epoch_days(seen).is_some_and(|day| day <= cutoff)
        })
        .collect()
}

fn moved<'a>(live: &[&'a Memory], unconfirmed: &HashSet<&str>) -> Vec<&'a Memory> {
    live.iter()
        .copied()
        .filter(|m| {
            m.moved_from.is_some()
                && m.moved_on.as_ref().is_some_and(|on| {
                    !unconfirmed.contains(m.handle.as_str())
                        && m.last_observed.as_ref().is_none_or(|seen| seen < on)
                })
        })
        .collect()
}

/// `_decision_pairs`: the pairs that may say the same, and the project `state` ones (oldest first).
fn split_pairs(found: Vec<matching::Pair<'_>>) -> (Vec<Couple<'_>>, Vec<Couple<'_>>) {
    let (mut same, mut state) = (Vec::new(), Vec::new());
    for (a, b, _) in found {
        if a.kind == "state" && b.kind == "state" && a.scope == "project" && b.scope == "project" {
            let rank = |m: &Memory| {
                (
                    date_or(m.created.as_ref(), DATE_MIN).to_owned(),
                    m.handle.clone(),
                )
            };
            if rank(b) < rank(a) {
                state.push((b, a));
            } else {
                state.push((a, b));
            }
        } else {
            same.push((a, b));
        }
    }
    (same, state)
}

/// `_decisions`: the decision items of one folder from what the loader returned: superseded memories and unreadable
/// files are left out.
#[must_use]
pub fn decisions<'a>(loaded: &'a [Memory], today: &str, options: Options<'_>) -> Decisions<'a> {
    let Options { since, mut budget } = options;
    let kept: Vec<&Memory> = loaded
        .iter()
        .filter(|m| m.error.is_none() && m.superseded_by.is_none())
        .collect();
    let live: Vec<&Memory> = kept.iter().copied().filter(|m| m.is_live(today)).collect();
    let among = since.map(|since| changed_since(&live, since));
    let among = among.as_deref();
    let refuted = matching::refuted_pairs(&kept, today, among, budget.as_deref_mut())
        .into_iter()
        .map(|(a, r, _)| (a, r))
        .collect();
    let (same, state) = split_pairs(matching::pairs(&kept, today, among, budget.as_deref_mut()));
    let unconfirmed: HashSet<&str> = kept
        .iter()
        .filter(|m| sightings::standing(m) == Some("unconfirmed"))
        .map(|m| m.handle.as_str())
        .collect();
    Decisions {
        refuted,
        same,
        state,
        seen: live
            .iter()
            .copied()
            .filter(|m| m.scope == "project" && observed_often(m) && m.promote.is_none())
            .collect(),
        stale: stale(&live, today, &unconfirmed),
        moved: moved(&live, &unconfirmed),
        pairs_checked: budget.is_none_or(|budget| !budget.exhausted),
    }
}
