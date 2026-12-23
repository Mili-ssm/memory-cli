//! The decision items of one folder's curation queue and the counts behind "Curation due"
//! (`commands/curate.py`: `Decisions`, `_decisions`, `_changed_since`).
//!
//! The "no short form" kind is `fill`; the "Curation due" line of session start, with its passes and marks, is
//! `session`.

mod fill;
mod session;

pub(in crate::memories) use fill::project_key;
pub use fill::{Attempts, FILL_ATTEMPTS, Fill, attempt_count, claim_digest, fill_key};
pub use session::{Due, Folder, Marks, PAIR_WORK, Passes, Scan, due_counts, due_line};

use super::Unsupported;
use super::matching::{self, Budget};
use super::{Memory, Scope, sightings};
use crate::py::dates::epoch_days;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use std::collections::{BTreeMap, HashSet};

const STALE_DAYS: i64 = 90;
/// The longest lifetime a memory may be given (`lifetimes.MAX_DAYS`); `today` plus it must stay a Python `date`.
const LONGEST_LIFETIME_DAYS: i64 = 36_500;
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
    pub nofill: Vec<&'a Memory>,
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
            ("nofill", &self.nofill),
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
/// then, `budget` is spent by those comparisons, `fill` turns on the "no short form" kind (the memories of a project
/// folder already marked `from repository`).
#[derive(Default)]
pub struct Options<'a> {
    pub since: Option<Since<'a>>,
    pub budget: Option<&'a mut Budget>,
    pub fill: Option<Fill<'a>>,
}

/// The `since` day and how a memory's file write day is read. The lookup is injected: `Since::of_files` reads file
/// metadata and the system zone, lazily and only for the memories `changed_since` asks about (as Python does);
/// tests pass a closure, so the decision over days needs no files.
#[derive(Clone, Copy)]
pub struct Since<'a> {
    pub date: &'a str,
    pub written: &'a dyn Fn(&Memory) -> Result<Option<i64>, Unsupported>,
}

impl<'a> Since<'a> {
    /// `since` with the write day read from the memory's file.
    #[must_use]
    pub fn of_files(date: &'a str) -> Self {
        Self {
            date,
            written: &written_day,
        }
    }
}

fn date_or<'a>(date: Option<&'a String>, default: &'a str) -> &'a str {
    date.map_or(default, String::as_str)
}

/// The day a file was last written in the local zone (`TZ` or the system's), as days since the epoch; `None` when the
/// file cannot be read, as `_changed_since` reads it.
///
/// # Errors
/// [`Unsupported`] for a write time outside the years 1 to 9999: Python's `date.fromtimestamp` raises there (or
/// fails with an `OSError` it catches, at the far end), and the folder's count is dropped.
fn written_day(memory: &Memory) -> Result<Option<i64>, Unsupported> {
    let Some(path) = memory.path.as_ref() else {
        return Ok(None);
    };
    let Some(modified) = std::fs::metadata(path).ok().and_then(|m| m.modified().ok()) else {
        return Ok(None);
    };
    let out_of_range = || {
        Unsupported::new(format!(
            "{}: its write time is outside the years 1 to 9999; touch the file",
            path.display()
        ))
    };
    let moment = Timestamp::try_from(modified).map_err(|_| out_of_range())?;
    let day = TimeZone::system().to_datetime(moment).date();
    if day.year() < 1 {
        return Err(out_of_range());
    }
    Ok(epoch_days(&day.to_string()))
}

/// `_changed_since`: handles of the memories changed on or after `since`, newest change first: created then, or
/// its file written then, or no `created`, or the file cannot be read.
fn changed_since(live: &[&Memory], since: Since<'_>) -> Result<Vec<String>, Unsupported> {
    let since_day = epoch_days(since.date).unwrap_or(0);
    let max_day = epoch_days(DATE_MAX).unwrap_or(0);
    let mut found: Vec<(i64, &str)> = Vec::new();
    for m in live {
        let written = (since.written)(m)?;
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
    Ok(found.into_iter().map(|(_, h)| h.to_owned()).collect())
}

/// Whether Python's date arithmetic on `today` (the stale cutoff, a lifetime's end) stays inside `date.min` and
/// `date.max`; where it overflows Python raises and drops the folder's count.
fn arithmetic_holds(today: &str) -> bool {
    let (Some(day), Some(min), Some(max)) = (
        epoch_days(today),
        epoch_days(DATE_MIN),
        epoch_days(DATE_MAX),
    ) else {
        return false;
    };
    day - STALE_DAYS >= min && day + LONGEST_LIFETIME_DAYS <= max
}

/// `not m.promote`: no `promote` mark, or an empty one.
fn unpromoted(memory: &Memory) -> bool {
    memory.promote.is_none_or(str::is_empty)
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
        if a.kind == "state"
            && b.kind == "state"
            && a.scope == Scope::Project
            && b.scope == Scope::Project
        {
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

/// `_decision_nofill`: the memories the fill will not write; none without `fill`.
fn nofill<'a>(
    kept: &[&'a Memory],
    fill: Option<Fill<'_>>,
    today: &str,
) -> Result<Vec<&'a Memory>, Unsupported> {
    let Some(fill) = fill else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for memory in kept {
        let wont = match fill.tracked.filter(|marks| marks.marks(&memory.handle)) {
            Some(_) => {
                let mut marked = (*memory).clone();
                marked.mark_repository();
                fill.wont_write(&marked, today)?
            }
            None => fill.wont_write(memory, today)?,
        };
        if wont {
            found.push(*memory);
        }
    }
    Ok(found)
}

/// `_decisions`: the decision items of one folder from what the loader returned: superseded memories and unreadable
/// files are left out.
///
/// # Errors
/// [`Unsupported`] where Python's `_decisions` raises: a day whose date arithmetic overflows, or a file write time
/// outside the years 1 to 9999 (with `since`).
pub fn decisions<'a>(
    loaded: &'a [Memory],
    today: &str,
    options: Options<'_>,
) -> Result<Decisions<'a>, Unsupported> {
    if !arithmetic_holds(today) {
        return Err(Unsupported::new(
            format!("the day {today} is too close to the years 1 or 9999 to count from"),
        ));
    }
    let Options {
        since,
        mut budget,
        fill,
    } = options;
    let kept: Vec<&Memory> = loaded
        .iter()
        .filter(|m| m.error.is_none() && m.superseded_by.is_none())
        .collect();
    let live: Vec<&Memory> = kept.iter().copied().filter(|m| m.is_live(today)).collect();
    let among = since.map(|since| changed_since(&live, since)).transpose()?;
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
    Ok(Decisions {
        refuted,
        same,
        state,
        seen: live
            .iter()
            .copied()
            .filter(|m| m.scope == Scope::Project && observed_often(m) && unpromoted(m))
            .collect(),
        stale: stale(&live, today, &unconfirmed),
        nofill: nofill(&kept, fill, today)?,
        moved: moved(&live, &unconfirmed),
        pairs_checked: budget.is_none_or(|budget| !budget.exhausted),
    })
}

#[cfg(test)]
mod tests {
    use super::{LABELS, Since, changed_since, unpromoted};
    use crate::memories::{Memory, Scope};

    #[test]
    fn an_empty_promote_mark_counts_as_none() {
        let mut memory = Memory::base(Scope::Project, "m");
        assert!(unpromoted(&memory));
        memory.promote = Some("");
        assert!(unpromoted(&memory));
        memory.promote = Some("no");
        assert!(!unpromoted(&memory));
    }

    #[test]
    fn changed_since_decides_from_the_days_it_is_given() {
        let mut old = Memory::base(Scope::Project, "old");
        old.created = Some("2024-01-01".into());
        let mut touched = Memory::base(Scope::Project, "touched");
        touched.created = Some("2024-01-01".into());
        let written = |m: &Memory| Ok(Some(if m.handle == "touched" { 20_000 } else { 100 }));
        let since = Since {
            date: "2024-06-01",
            written: &written,
        };
        let live = [&old, &touched];
        assert_eq!(changed_since(&live, since).unwrap(), ["touched"]);
    }

    /// Without `tzdb-bundle-platform` jiff leaves a Windows system zone unknown, which reads as UTC.
    #[cfg(windows)]
    #[test]
    fn the_system_zone_resolves_on_windows() {
        assert_ne!(
            jiff::tz::TimeZone::system().iana_name(),
            Some("Etc/Unknown")
        );
    }

    #[test]
    fn the_labels_follow_python_s_order_with_the_fill_kind() {
        let names: Vec<_> = LABELS.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "refuted", "pair", "state", "seen", "stale", "nofill", "moved"
            ]
        );
    }
}
