//! The lines of the curation queue of `mem curate` (`commands/curate.py`: `_curate_report` and the
//! `_curate_*_lines` it joins, `_grouped_pairs`, `_by_reason`, `_tagged`).
//!
//! Pure: the decision items, the loaded memories and the lifetimes arrive as arguments. What Python words from a
//! tally of versions (`_curate_worse_lines`) is [`Unsupported`] only for a date it cannot subtract, so the caller
//! hands the call to Python.

use crate::memories::curation::Decisions;
use crate::memories::rules::choose;
use crate::memories::search::{Stage, stage};
use crate::memories::show::tally_line;
use crate::memories::sightings::{Tally, got_worse, projects, reword_note, sessions, tallies};
use crate::memories::{
    Memory, SHORT_LIMIT, Scope, Unsupported, differing_words, quarantined, standing,
};
use crate::py::squash;
use std::collections::{BTreeMap, HashSet};

const STALE_DAYS: i64 = 90;
const FREQUENT: u32 = 3;
/// `_CLAIM_PREVIEW_CHARS`: a claim longer than this is cut in a listing.
const PREVIEW_CHARS: usize = 160;
/// `_PROJECT_SYNTHESIS_MIN_MEMORIES`.
const SYNTHESIS_MIN_MEMORIES: usize = 5;

/// One scope of the queue: what the loader returned without the superseded memories, and its decision items.
pub(super) struct Scoped<'a> {
    pub(super) scope: Scope,
    pub(super) memories: Vec<&'a Memory>,
    pub(super) found: Decisions<'a>,
}

/// What the lines take besides the scopes.
pub(super) struct Settings<'a> {
    pub(super) today: &'a str,
    /// The words that name the scope in the ended line: ` --global`, empty for `--project`, ` --all`.
    pub(super) scope_words: &'static str,
    /// `memory_lifetimes(args, m).of("forget_after")`.
    pub(super) forget_after: &'a dyn Fn(&Memory) -> Option<i64>,
    /// The project has a folder for syntheses with none in it, and `--global` was not asked: the "none yet" block
    /// may print.
    pub(super) no_project_synthesis: bool,
    /// The unreadable and possibly stale project synthesis blocks, printed before the "none yet" one.
    pub(super) synthesis_lines: &'a [String],
    /// Both scopes as loaded, superseded memories included: the cap of the rules block counts what the scope not
    /// asked for holds too.
    pub(super) raw_project: &'a [Memory],
    pub(super) raw_global: &'a [Memory],
    /// `MEM_LOADED_RULES=off` (`_rules_off`).
    pub(super) rules_off: bool,
}

/// `counted`: `1 file`, `2 files`.
fn counted(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// `preview`: the claim on one line, cut with an ellipsis.
fn preview(claim: &str) -> String {
    let flat = squash(claim);
    if flat.chars().count() <= PREVIEW_CHARS {
        flat
    } else {
        let mut cut: String = flat.chars().take(PREVIEW_CHARS - 1).collect();
        cut.push('\u{2026}');
        cut
    }
}

/// `_tagged`.
fn tagged(memory: &Memory, extra: &str) -> String {
    let created = memory.created.as_deref().unwrap_or("undated");
    format!(
        "  m:{}  [{}, {created}{extra}]  {}",
        memory.handle,
        memory.kind,
        preview(&memory.claim)
    )
}

/// `_memory_differ_in`: `None` when only numbers differ and the cut claims show them.
fn memory_differ_in(a: &str, b: &str) -> Option<String> {
    let found = differing_words(a, b);
    if found.is_empty() {
        return Some("differ in: wording only".to_owned());
    }
    let seen = format!("{} {}", preview(a), preview(b));
    let words: Vec<&String> = found
        .iter()
        .filter(|w| !(w.bytes().all(|c| c.is_ascii_digit()) && shown_as_word(&seen, w)))
        .collect();
    (!words.is_empty()).then(|| {
        format!(
            "differ in: {}",
            words
                .iter()
                .map(|w| w.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

/// `re.search(rf"(?<!\w){w}(?!\w)", seen)` for a word of digits.
fn shown_as_word(seen: &str, word: &str) -> bool {
    let is_word = |c: char| c == '_' || c.is_alphanumeric();
    seen.match_indices(word).any(|(at, _)| {
        !seen[..at].chars().next_back().is_some_and(is_word)
            && !seen[at + word.len()..].chars().next().is_some_and(is_word)
    })
}

/// `_by_reason`: items as (reason, handle, claim, extra lines); a reason shared by two or more is a heading with
/// the items under it, in the order of first appearance.
fn by_reason(items: Vec<(String, String, String, Vec<String>)>) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: BTreeMap<String, Vec<(String, String, Vec<String>)>> = BTreeMap::new();
    for (reason, handle, claim, extra) in items {
        if !groups.contains_key(&reason) {
            order.push(reason.clone());
        }
        groups
            .entry(reason)
            .or_default()
            .push((handle, claim, extra));
    }
    let mut out = Vec::new();
    for reason in order {
        let members = groups.remove(&reason).unwrap_or_default();
        if let [(handle, claim, extra)] = members.as_slice() {
            out.push(format!("  {handle}  {reason}  {claim}"));
            out.extend(extra.iter().cloned());
            continue;
        }
        out.push(format!("  {reason}:"));
        for (handle, claim, extra) in members {
            out.push(format!("    {handle}  {claim}"));
            out.extend(extra);
        }
    }
    out
}

type Couple<'a> = (&'a Memory, &'a Memory);

/// `_most_paired`: the (scope, handle) of the memory in the most pairs, ties by handle then scope.
fn most_paired(pairs: &[Couple<'_>]) -> (&'static str, String) {
    let mut count: BTreeMap<(&'static str, &str), usize> = BTreeMap::new();
    for (a, b) in pairs {
        for m in [a, b] {
            *count
                .entry((m.scope.name(), m.handle.as_str()))
                .or_insert(0) += 1;
        }
    }
    let ((scope, handle), _) = count
        .iter()
        .min_by(|((scope_a, handle_a), n_a), ((scope_b, handle_b), n_b)| {
            n_b.cmp(n_a)
                .then_with(|| handle_a.cmp(handle_b))
                .then_with(|| scope_a.cmp(scope_b))
        })
        .expect("a pair holds two memories");
    (scope, (*handle).to_owned())
}

/// `_grouped_pairs`: the memory in the most remaining pairs first with its line, then one indented line per
/// partner with its `differ in` below; each pair once.
fn grouped_pairs(pairs: &[Couple<'_>]) -> Vec<String> {
    let mut left: Vec<Couple<'_>> = pairs.to_vec();
    let mut out = Vec::new();
    while !left.is_empty() {
        let (scope, handle) = most_paired(&left);
        let is_top = |m: &Memory| m.scope.name() == scope && m.handle == handle;
        let mut head = left[0].0;
        let mut lines: Vec<(String, String, Option<String>)> = Vec::new();
        let mut rest = Vec::new();
        for (a, b) in left {
            let other = if is_top(a) {
                head = a;
                b
            } else if is_top(b) {
                head = b;
                a
            } else {
                rest.push((a, b));
                continue;
            };
            let differ = memory_differ_in(&head.claim, &other.claim).map(|d| format!("      {d}"));
            lines.push((
                other.handle.clone(),
                format!("  {}", tagged(other, "")),
                differ,
            ));
        }
        left = rest;
        out.push(tagged(head, ""));
        lines.sort_by(|x, y| (&x.0, &x.1).cmp(&(&y.0, &y.1)));
        for (_, line, differ) in lines {
            out.push(line);
            out.extend(differ);
        }
    }
    out
}

fn refuted_lines(scopes: &[Scoped<'_>]) -> Vec<String> {
    let again: Vec<&Couple<'_>> = scopes.iter().flat_map(|s| &s.found.refuted).collect();
    if again.is_empty() {
        return Vec::new();
    }
    let mut out = vec![
        "written again after being refuted (decide: mem refute <h>, or mem distinct <a> <b> if it is a different claim)".to_owned(),
    ];
    for (live, refuted) in again {
        out.push(tagged(live, ""));
        out.push(tagged(refuted, ", refuted"));
    }
    out
}

fn same_lines(scopes: &[Scoped<'_>]) -> Vec<String> {
    let same: Vec<Couple<'_>> = scopes
        .iter()
        .flat_map(|s| s.found.same.iter().copied())
        .collect();
    if same.is_empty() {
        return Vec::new();
    }
    let mut out = vec![
        "same or opposite? (decide: mem merge <keep> <drop>, or keep both and say so in the body)"
            .to_owned(),
    ];
    out.extend(grouped_pairs(&same));
    out
}

fn state_lines(scopes: &[Scoped<'_>]) -> Vec<String> {
    let state: Vec<&Couple<'_>> = scopes.iter().flat_map(|s| &s.found.state).collect();
    if state.is_empty() {
        return Vec::new();
    }
    let mut out = vec![
        "newer state of the same project? (decide: mem supersede <old> <new>, or mem distinct <a> <b>)"
            .to_owned(),
    ];
    for (old, new) in state {
        out.push(tagged(old, ""));
        out.push(format!("    -> {}", tagged(new, "").trim_start()));
    }
    out
}

/// `_curate_ended_lines`: one summary line for the memories whose end date is past.
fn ended_lines(every: &[&Memory], settings: &Settings<'_>) -> Vec<String> {
    let (mut cold, mut gone) = (0, 0);
    for m in every
        .iter()
        .filter(|m| m.status == "active" && !quarantined(m))
    {
        match stage(m, settings.today, (settings.forget_after)(m)) {
            Some(Stage::Cold) => cold += 1,
            Some(Stage::Forgotten) => gone += 1,
            _ => {}
        }
    }
    if cold == 0 && gone == 0 {
        return Vec::new();
    }
    vec![format!(
        "{cold} cold and {gone} forgotten by date: mem memories --dead{} shows them with their stage, mem observe <handle> renews one",
        settings.scope_words
    )]
}

fn seen_lines(scopes: &[Scoped<'_>]) -> Vec<String> {
    let frequent: Vec<&Memory> = scopes
        .iter()
        .flat_map(|s| s.found.seen.iter().copied())
        .collect();
    if frequent.is_empty() {
        return Vec::new();
    }
    let mut out = vec![format!(
        "seen {FREQUENT} times or more: general enough for a global lesson? (mem promote <h>)"
    )];
    out.extend(frequent.iter().map(|m| {
        format!(
            "  m:{}  observed {}  {}",
            m.handle,
            m.observed,
            preview(&m.claim)
        )
    }));
    out
}

fn stale_lines(scopes: &[Scoped<'_>]) -> Vec<String> {
    let stale: Vec<&Memory> = scopes
        .iter()
        .flat_map(|s| s.found.stale.iter().copied())
        .collect();
    if stale.is_empty() {
        return Vec::new();
    }
    let mut out = vec![format!(
        "not confirmed in {STALE_DAYS} days (decide: mem confirm <h> or mem forget <h>)"
    )];
    out.extend(stale.iter().filter_map(|m| {
        Some(format!(
            "  m:{}  {}  {}",
            m.handle,
            m.created.as_deref()?,
            preview(&m.claim)
        ))
    }));
    out
}

fn awaiting_lines(live: &[&Memory]) -> Vec<String> {
    let awaiting: Vec<&&Memory> = live
        .iter()
        .filter(|m| m.triage == Some("pending"))
        .collect();
    if awaiting.is_empty() {
        return Vec::new();
    }
    let mut out = vec![
        "general lesson, out of quarantine, awaiting triage (decide: mem triage accept <h>, mem triage reject <h>, or reword it with mem memory edit <h> --global and then accept)".to_owned(),
    ];
    let items = awaiting
        .iter()
        .map(|m| {
            let held = m
                .triage_reason
                .as_deref()
                .filter(|reason| !reason.is_empty())
                .map(|reason| format!("    held: {reason}"))
                .into_iter()
                .collect();
            (
                format!(
                    "{}, {}",
                    counted(sessions(m).len(), "session"),
                    counted(projects(m).len(), "project")
                ),
                format!("m:{}", m.handle),
                preview(&m.claim),
                held,
            )
        })
        .collect();
    out.extend(by_reason(items));
    out
}

/// `_curate_worse_lines`: the lessons whose balance got worse that the rules block loads, or leaves out over the
/// cap, among the scopes asked, with the last two tallies of each.
fn worse_lines(scopes: &[Scoped<'_>], settings: &Settings<'_>) -> Result<Vec<String>, Unsupported> {
    let choice = choose(settings.raw_project, settings.raw_global, settings.today);
    let found = choice
        .loaded
        .iter()
        .map(|m| (*m, true))
        .chain(choice.over_the_limit().map(|m| (m, false)));
    let worse: Vec<(&Memory, bool)> = found
        .filter(|(m, _)| {
            got_worse(m) && m.superseded_by.is_none() && scopes.iter().any(|s| s.scope == m.scope)
        })
        .collect();
    if worse.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = vec![
        "balance got worse after loading (decide: reword it or go back with mem memory edit <h> --short, drop it with mem forget <h>, or keep the wording with mem triage accept <h>)".to_owned(),
    ];
    for (m, loaded) in worse {
        let state = if settings.rules_off {
            "rules off"
        } else if loaded {
            "loaded"
        } else {
            "left out by the cap"
        };
        let note = reword_note(m);
        let note = if note.is_empty() {
            note
        } else {
            format!("; {note}")
        };
        out.push(format!(
            "  m:{}  {state}{note}  {}",
            m.handle,
            preview(&m.claim)
        ));
        out.extend(tally_lines(m, settings.today)?);
    }
    Ok(out)
}

/// The last two tallies of a lesson, each up to the day of the next version, the last up to today.
///
/// # Errors
/// [`Unsupported`] when `days_between` has no answer for a tally (a day that does not parse as a date, or two days
/// too far apart): Python's own date arithmetic decides there.
fn tally_lines(memory: &Memory, today: &str) -> Result<Vec<String>, Unsupported> {
    let all = tallies(memory);
    let first = all.len().saturating_sub(2);
    let found: &[Tally] = &all[first..];
    let ends = found
        .iter()
        .skip(1)
        .map(|t| t.since.as_str())
        .chain([today]);
    found
        .iter()
        .zip(ends)
        .enumerate()
        .map(|(i, (tally, end))| {
            tally_line(first + i + 1, tally, end)
                .map(|line| format!("    {line}"))
                .ok_or_else(|| {
                    Unsupported::new(format!(
                        "m:{}: its tally since {} has no day count; fix that date",
                        memory.handle, tally.since
                    ))
                })
        })
        .collect()
}

fn quarantine_lines(every: &[&Memory]) -> Vec<String> {
    let held = every
        .iter()
        .filter(|m| m.status == "active" && quarantined(m))
        .count();
    if held == 0 {
        return Vec::new();
    }
    vec![format!(
        "in quarantine: {}, not shown to a reader until corroborated (mem memories --global --quarantine)",
        counted(held, "general lesson")
    )]
}

fn unconfirmed_lines(live: &[&Memory], unconfirmed: &HashSet<&str>) -> Vec<String> {
    let waiting: Vec<&&Memory> = live
        .iter()
        .filter(|m| unconfirmed.contains(m.handle.as_str()) && !quarantined(m))
        .collect();
    if waiting.is_empty() {
        return Vec::new();
    }
    let mut out = vec![
        "from a transcript, not confirmed yet (decide: mem forget <h>, or leave it; it is confirmed only when another session shows it)".to_owned(),
    ];
    let items = waiting
        .iter()
        .map(|m| {
            (
                format!(
                    "{}, {}",
                    m.weight.unwrap_or("medium"),
                    counted(sessions(m).len(), "session")
                ),
                format!("m:{}", m.handle),
                preview(&m.claim),
                Vec::new(),
            )
        })
        .collect();
    out.extend(by_reason(items));
    out
}

fn unread_lines(live: &[&Memory]) -> Vec<String> {
    let unread = live
        .iter()
        .filter(|m| {
            m.short_by == Some("model") && m.short.as_deref().is_some_and(|s| !s.is_empty())
        })
        .count();
    if unread == 0 {
        return Vec::new();
    }
    vec![format!(
        "short forms nobody read: {unread} (mem rules --unread)"
    )]
}

fn nofill_lines(scopes: &[Scoped<'_>]) -> Vec<String> {
    let nofill: Vec<&Memory> = scopes
        .iter()
        .flat_map(|s| s.found.nofill.iter().copied())
        .collect();
    if nofill.is_empty() {
        return Vec::new();
    }
    let mut out = vec![format!(
        "established, but the automatic fill will not write its short form (it gave up, or never tries a repository-tracked or strong unconfirmed project lesson); write one of at most {SHORT_LIMIT} characters and pick a topic: mem memory edit m:<h> --short '<text>' --topic <t>, with --global for a global lesson; add --user-read only when the owner wrote or read the text)"
    )];
    out.extend(
        nofill
            .iter()
            .map(|m| format!("  m:{}  {}", m.handle, preview(&m.claim))),
    );
    out
}

fn moved_lines(scopes: &[Scoped<'_>]) -> Vec<String> {
    let moved: Vec<&Memory> = scopes
        .iter()
        .flat_map(|s| s.found.moved.iter().copied())
        .collect();
    if moved.is_empty() {
        return Vec::new();
    }
    let mut out = vec![
        "moved here, not reviewed (decide: mem confirm <h> if it still holds, or mem supersede / mem forget)"
            .to_owned(),
    ];
    let items = moved
        .iter()
        .map(|m| {
            let since = m.moved_on.as_deref().unwrap_or("?");
            let from = m.moved_from.as_deref().unwrap_or("");
            let project = from.rsplit_once('/').map_or("", |(head, _)| head);
            (
                format!("moved from {project}, not reviewed since {since}"),
                format!("m:{}", m.handle),
                preview(&m.claim),
                Vec::new(),
            )
        })
        .collect();
    out.extend(by_reason(items));
    out
}

/// `_curate_project_syntheses` when the project holds none: the "none yet" block, for five active memories or more.
fn no_synthesis_lines(scopes: &[Scoped<'_>], today: &str) -> Vec<String> {
    let active = scopes
        .iter()
        .filter(|s| s.scope == Scope::Project)
        .flat_map(|s| &s.memories)
        .filter(|m| m.error.is_none() && m.is_live(today))
        .count();
    if active < SYNTHESIS_MIN_MEMORIES {
        return Vec::new();
    }
    vec![
        "-- project syntheses: none yet --".to_owned(),
        format!(
            "{active} active memories and no project synthesis: organize them (see the memory-curation skill)."
        ),
    ]
}

/// `_curate_report`: every decision the owner or the pipeline has to take, as the lines `mem curate` prints.
///
/// # Errors
/// [`Unsupported`] for a day the tallies of a lesson that got worse cannot be dated from (see `tally_lines`).
pub(super) fn lines(
    scopes: &[Scoped<'_>],
    settings: &Settings<'_>,
) -> Result<Vec<String>, Unsupported> {
    let every: Vec<&Memory> = scopes
        .iter()
        .flat_map(|s| s.memories.iter().copied())
        .filter(|m| m.error.is_none())
        .collect();
    let live: Vec<&Memory> = every
        .iter()
        .copied()
        .filter(|m| m.is_live(settings.today))
        .collect();
    let unconfirmed: HashSet<&str> = every
        .iter()
        .filter(|m| standing(m) == Some("unconfirmed"))
        .map(|m| m.handle.as_str())
        .collect();
    let mut out = Vec::new();
    out.extend(refuted_lines(scopes));
    out.extend(same_lines(scopes));
    out.extend(state_lines(scopes));
    out.extend(ended_lines(&every, settings));
    out.extend(seen_lines(scopes));
    out.extend(stale_lines(scopes));
    out.extend(awaiting_lines(&live));
    out.extend(worse_lines(scopes, settings)?);
    out.extend(quarantine_lines(&every));
    out.extend(unconfirmed_lines(&live, &unconfirmed));
    out.extend(unread_lines(&live));
    out.extend(nofill_lines(scopes));
    out.extend(moved_lines(scopes));
    out.extend(settings.synthesis_lines.iter().cloned());
    if settings.no_project_synthesis {
        out.extend(no_synthesis_lines(scopes, settings.today));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{by_reason, grouped_pairs, preview, shown_as_word};
    use crate::memories::{Memory, Scope};

    fn memory(handle: &str, claim: &str) -> Memory {
        let mut memory = Memory::base(Scope::Project, handle);
        memory.claim = claim.to_owned();
        memory.created = Some("2026-12-01".to_owned());
        memory
    }

    #[test]
    fn a_long_claim_is_cut_with_an_ellipsis_on_one_line() {
        assert_eq!(preview("a \n  b"), "a b");
        let cut = preview(&"x".repeat(200));
        assert_eq!(cut.chars().count(), 160);
        assert!(cut.ends_with('\u{2026}'));
    }

    #[test]
    fn a_shared_reason_is_a_heading_and_a_single_one_stays_on_its_line() {
        let item = |reason: &str, handle: &str| {
            (
                reason.to_owned(),
                handle.to_owned(),
                "claim".to_owned(),
                Vec::new(),
            )
        };
        let lines = by_reason(vec![
            item("r1", "m:a"),
            item("r2", "m:b"),
            item("r1", "m:c"),
        ]);
        assert_eq!(
            lines,
            [
                "  r1:",
                "    m:a  claim",
                "    m:c  claim",
                "  m:b  r2  claim"
            ]
        );
    }

    #[test]
    fn a_number_counts_as_shown_only_as_a_whole_word() {
        assert!(shown_as_word("retry 3 times", "3"));
        assert!(!shown_as_word("retry v3 times", "3"));
        assert!(!shown_as_word("retry 33 times", "3"));
    }

    #[test]
    fn the_memory_in_most_pairs_heads_its_partners() {
        let (a, b, c) = (
            memory("a", "cache retries three times"),
            memory("b", "cache never retries three times"),
            memory("c", "cache retries four times"),
        );
        let lines = grouped_pairs(&[(&a, &b), (&b, &c)]);
        assert_eq!(
            lines[0],
            "  m:b  [lesson, 2026-12-01]  cache never retries three times"
        );
        assert_eq!(lines.len(), 1 + 2 + 2);
        assert!(lines[2].starts_with("      differ in: "));
    }
}
