//! What the pass does for one group: merges inside a project, a merge of global members, then the global record,
//! its sightings and the links of the project members.

use super::collect::path_order;
use super::{Group, Lesson, Project};
use crate::memories::{Memory, Scope, WEIGHTS, case_of, counted, has_case, session_key};
use crate::memories::{sessions, sighting_entry};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ActionKind {
    #[default]
    Merge,
    MergeGlobal,
    WriteGlobal,
    Sighting,
    Cases,
    Link,
}

impl ActionKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ActionKind::Merge => "merge",
            ActionKind::MergeGlobal => "merge_global",
            ActionKind::WriteGlobal => "write_global",
            ActionKind::Sighting => "sighting",
            ActionKind::Cases => "cases",
            ActionKind::Link => "link",
        }
    }
}

/// One step; `kind` decides which fields are used.
///
/// - `Merge`: `keep`, `drop` (lesson ids of one `project`).
/// - `MergeGlobal`: `keep`, `drop` (lesson ids of two global records).
/// - `WriteGlobal`: `claim`, `context`, `record_kind`, `weight`, `entries` (sighting entries, each session once with
///   the key of the first project that holds it), `members` (ids of the kept project records that stand for it),
///   `cases` (raw `log` entries of the member records for these sessions).
/// - `Sighting`: `target` (a global handle), `entry`, `cases` (raw `log` entries of the members for its session).
/// - `Cases`: `target` (a global handle that already counts the session), `entry`, `cases` (only the entries the
///   target lacks).
/// - `Link`: `member` (lesson id), `project`, `target` (`None` when it is this group's `WriteGlobal`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Action {
    pub kind: ActionKind,
    pub keep: Option<String>,
    pub drop: Option<String>,
    pub project: Option<Project>,
    pub claim: Option<String>,
    pub context: Option<String>,
    pub record_kind: Option<&'static str>,
    pub weight: Option<&'static str>,
    pub entries: Vec<String>,
    pub members: Vec<String>,
    pub target: Option<String>,
    pub entry: Option<String>,
    pub member: Option<String>,
    pub cases: Vec<String>,
}

/// The lessons a kept project lesson stands for, itself among them.
type Stands<'a> = Vec<(&'a Lesson, Vec<&'a Lesson>)>;

/// The first of the oldest lessons; one with no date counts as the newest.
fn oldest<'a>(lessons: &[&'a Lesson]) -> Option<&'a Lesson> {
    lessons.iter().copied().min_by_key(|x| {
        (
            x.memory.created.as_deref().unwrap_or("9999-12-31"),
            &x.memory.handle,
        )
    })
}

/// The raw `log` entries of `lessons` whose case is for one of `wanted`, each once, by date (stable).
fn cases_of(lessons: &[&Lesson], wanted: &HashSet<&str>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut found: Vec<(String, &String)> = lessons
        .iter()
        .flat_map(|x| &x.memory.log)
        .filter_map(|entry| {
            let case = case_of(entry)?;
            (wanted.contains(case.session) && seen.insert(entry)).then_some((case.on, entry))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found.into_iter().map(|(_, entry)| entry.clone()).collect()
}

/// Every lesson of the list but `keep`, by id.
fn dropped<'a>(lessons: &[&'a Lesson], keep: &Lesson) -> Vec<&'a Lesson> {
    let mut others: Vec<&Lesson> = lessons
        .iter()
        .copied()
        .filter(|x| !std::ptr::eq(*x, keep))
        .collect();
    others.sort_by(|a, b| a.id.cmp(&b.id));
    others
}

/// The merges inside each project, and what each kept project lesson stands for.
fn project_merges<'a>(members: &[&'a Lesson]) -> (Vec<Action>, Stands<'a>) {
    let mut held: Vec<(&Project, &Lesson)> = members
        .iter()
        .filter(|x| x.scope == Scope::Project)
        .filter_map(|x| x.project.as_ref().map(|p| (p, *x)))
        .collect();
    held.sort_by(|a, b| path_order(&a.0.path, &b.0.path));
    let mut out = Vec::new();
    let mut stands = Vec::new();
    for group in held.chunk_by(|a, b| path_order(&a.0.path, &b.0.path).is_eq()) {
        let same: Vec<&Lesson> = group.iter().map(|(_, x)| *x).collect();
        let Some(keep) = oldest(&same) else { continue };
        out.extend(dropped(&same, keep).into_iter().map(|other| Action {
            kind: ActionKind::Merge,
            keep: Some(keep.id.clone()),
            drop: Some(other.id.clone()),
            project: Some(group[0].0.clone()),
            ..Action::default()
        }));
        stands.push((keep, same));
    }
    (out, stands)
}

/// The merges of the global members, and the one that is kept.
fn global_merges<'a>(members: &[&'a Lesson]) -> (Vec<Action>, Option<&'a Lesson>) {
    let globals: Vec<&Lesson> = members
        .iter()
        .copied()
        .filter(|x| x.scope == Scope::Global)
        .collect();
    let Some(keep) = oldest(&globals) else {
        return (Vec::new(), None);
    };
    let out = dropped(&globals, keep)
        .into_iter()
        .map(|other| Action {
            kind: ActionKind::MergeGlobal,
            keep: Some(keep.id.clone()),
            drop: Some(other.id.clone()),
            ..Action::default()
        })
        .collect();
    (out, Some(keep))
}

/// The sighting entry of each session, as the first member in order that holds it gives it; in that order.
fn first_entries(general: &Stands<'_>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (keep, held) in general {
        let key = keep.project.as_ref().map(|p| p.key.as_str());
        for session in held.iter().flat_map(|y| sessions(&y.memory)) {
            if seen.insert(session.clone()) {
                out.push(sighting_entry(&session, key));
            }
        }
    }
    out
}

fn weight_rank(weight: &str) -> usize {
    WEIGHTS
        .iter()
        .position(|w| *w == weight)
        .unwrap_or_default()
}

fn write_global(
    group: &Group,
    general: &Stands<'_>,
    held: &[&Lesson],
    entries: Vec<String>,
) -> Option<Action> {
    let origin = oldest(held)?;
    let weight = held
        .iter()
        .map(|y| y.memory.weight.unwrap_or("medium"))
        .max_by_key(|w| weight_rank(w))?;
    let keys: Vec<String> = entries.iter().filter_map(|e| session_key(e)).collect();
    let wanted = keys.iter().map(String::as_str).collect();
    Some(Action {
        kind: ActionKind::WriteGlobal,
        claim: Some(group.claim.clone()),
        context: Some(group.context.clone()).filter(|c| !c.is_empty()),
        record_kind: Some(origin.memory.kind),
        weight: Some(weight),
        cases: cases_of(held, &wanted),
        entries,
        members: general.iter().map(|(x, _)| x.id.clone()).collect(),
        ..Action::default()
    })
}

/// A sighting for each entry the target lacks, a `Cases` step for an entry it counts but lacks cases of.
fn target_actions(target: &Memory, entries: Vec<String>, held: &[&Lesson]) -> Vec<Action> {
    let mut out = Vec::new();
    for entry in entries {
        let key = session_key(&entry).unwrap_or_default();
        let carried = cases_of(held, &HashSet::from([key.as_str()]));
        let step = |kind, entry, cases| Action {
            kind,
            target: Some(target.handle.clone()),
            entry: Some(entry),
            cases,
            ..Action::default()
        };
        if !counted(target, &entry) {
            out.push(step(ActionKind::Sighting, entry, carried));
            continue;
        }
        let missing: Vec<String> = carried
            .into_iter()
            .filter(|raw| case_of(raw).is_some_and(|c| !has_case(target, &key, c.outcome)))
            .collect();
        if !missing.is_empty() {
            out.push(step(ActionKind::Cases, entry, missing));
        }
    }
    out
}

/// The steps for the members of reach `general`: the record that stands for them and one link for each.
fn general_actions(group: &Group, stands: Stands<'_>, keep: Option<&Lesson>) -> Vec<Action> {
    // a member with no session holds no evidence: it is neither written, sighted nor linked
    let mut general: Stands<'_> = stands
        .into_iter()
        .filter(|(_, held)| {
            held.iter().any(|y| !sessions(&y.memory).is_empty())
                && held.iter().any(|y| y.reach() == "general")
        })
        .collect();
    general.sort_by(|a, b| a.0.id.cmp(&b.0.id));
    if general.is_empty() {
        return Vec::new();
    }
    let entries = first_entries(&general);
    let held: Vec<&Lesson> = general
        .iter()
        .flat_map(|(_, held)| held.iter().copied())
        .collect();
    let mut out = match keep {
        None => write_global(group, &general, &held, entries)
            .into_iter()
            .collect(),
        Some(keep) => target_actions(&keep.memory, entries, &held),
    };
    out.extend(general.iter().map(|(x, _)| Action {
        kind: ActionKind::Link,
        member: Some(x.id.clone()),
        project: x.project.clone(),
        target: keep.map(|k| k.memory.handle.clone()),
        ..Action::default()
    }));
    out
}

/// The steps for one group, in order. A merged record stands for the ones dropped into it: its sessions are their
/// union, and it is general when any of them is. Members of reach `project` from different projects produce no
/// action. Only a global member of the group is a target.
///
/// # Panics
/// For a group that names an id `lessons` lacks: groups come from `validate_groups` over the same lessons.
#[must_use]
pub fn actions(group: &Group, lessons: &[Lesson]) -> Vec<Action> {
    let by_id: HashMap<&str, &Lesson> = lessons.iter().map(|x| (x.id.as_str(), x)).collect();
    let members: Vec<&Lesson> = group.ids.iter().map(|id| by_id[id.as_str()]).collect();
    let (mut out, stands) = project_merges(&members);
    let (merged, keep) = global_merges(&members);
    out.extend(merged);
    out.extend(general_actions(group, stands, keep));
    out
}
