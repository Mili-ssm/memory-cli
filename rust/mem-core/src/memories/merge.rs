//! `mem merge` (`commands/memory/pairs.py::cmd_merge`, `_two`, `_merge_pair`, `shared.py::_act`): fold one memory
//! into another of the same scope: the kept one counts both observations, takes the other's body under a dated
//! heading and merges the logs and versions; the other is marked superseded by it.
//!
//! Native when both handles are in the scope the call names (the project's, or the global one with `--global`)
//! and the claims need no `--force` or the flag is given. A record from a session adds the merged sources and,
//! when the kept one is from a session, its standing (`_merge_session_changes`), as `settle apply` does. Everything else (a handle in another scope, a parent or child holding it,
//! the same handle twice, a record the port cannot write back) goes to Python before any write. The pair is
//! decided as `command::act` decides one memory, but the writes touch two records, so the driver is here.

use super::command::act::{Call, refusal};
use super::command::lifetimes::{Lifetimes, load_for};
use super::command::scope::Naming;
use super::command::{Outcome, decided_then_locked, refuse};
use super::edges::{Place, edge_entries};
use super::mark::with_note;
use super::matching::flagged_words;
use super::pair::{
    Located, Pair, PairFailure, finish, locate, locate_named, of_py, of_update, unwritable,
    writable_records,
};
use super::search::{Folders, unresolved};
use super::sightings::{
    merged_log, merged_versions, normalized_sources, sessions, standing, standing_changes,
};
use super::{Memory, Scope, log_before, update, writable};
use crate::config::Env;
use crate::py::strip;
use crate::usage;
use crate::yaml::Value;
use std::path::Path;

/// The pair and the observed count the merge writes, decided and not written.
struct Decision {
    pair: Pair,
    observed: u64,
    session: Vec<Change>,
    /// `lifetimes_for(args, keep.scope)`, loaded for every merge: what Python prints about it comes first.
    lifetimes: Lifetimes,
}

/// One frontmatter change: the key, `None` removing it.
pub type Change = (String, Option<Value>);

fn count(memory: &Memory) -> Result<u64, Outcome> {
    memory.observed.parse().map_err(|_| {
        refuse(&format!(
            "m:{}: its observed count `{}` is not a number that can be added; fix it",
            memory.handle, memory.observed
        ))
    })
}

/// `_merge_session_changes`, when either record comes from a session: the merged `sources`, and when the kept
/// record is one, its standing once the merge gives it enough evidence or a new session.
fn session_changes(
    place: &Place,
    (keep, drop): (&Memory, &Memory),
    (lifetimes, today): (&Lifetimes, &str),
) -> Result<Vec<Change>, Outcome> {
    if ![keep, drop]
        .iter()
        .any(|memory| memory.origin == Some("transcript"))
    {
        return Ok(Vec::new());
    }
    let held: Vec<&str> = keep
        .sources
        .iter()
        .chain(&drop.sources)
        .map(String::as_str)
        .collect();
    let mut sources = normalized_sources(&held);
    let list = |entries: &[String]| {
        Some(Value::List(
            entries.iter().cloned().map(Value::Str).collect(),
        ))
    };
    if keep.origin != Some("transcript") {
        return Ok(vec![("sources".to_owned(), list(&sources))]);
    }
    let folders = Folders::new(place.env, place.sandboxed).map_err(|why| unresolved(&why))?;
    sources.extend(edge_entries(place, &folders, &sources)?);
    let after = Memory {
        sources: sources.clone(),
        ..keep.clone()
    };
    let unconfirmed = lifetimes.end("unconfirmed", today)?;
    let mut changes = vec![("sources".to_owned(), list(&sources))];
    if standing(&after) == Some("established") || sessions(&after).len() > sessions(keep).len() {
        changes.extend(standing_changes(
            keep,
            &after,
            today,
            unconfirmed.as_deref(),
        ));
    }
    Ok(changes)
}

/// The sum of both counts, when this port can write both records back.
fn rewritable(keep: &Memory, drop: &Memory) -> Result<u64, Outcome> {
    if let Some(memory) = [keep, drop].iter().find(|memory| writable(memory).is_err()) {
        return Err(unwritable(memory));
    }
    count(keep)?.checked_add(count(drop)?).ok_or_else(|| {
        refuse("the observed counts of the two memories are too large to add; fix them")
    })
}

/// Where `settle apply` merges from.
pub struct Merging<'a> {
    pub env: &'a Env,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
    pub sandboxed: bool,
    pub today: &'a str,
}

/// What `_merge_pair` of these two records writes, decided before any lock: the observed count, and the changes of
/// a record from a session, with the global lifetimes. `settle apply` merges through this, with no `--force`.
///
/// # Errors
/// The refusal of a record that cannot be written back or a sum that cannot be made.
pub fn pair_decision(
    at: &Merging,
    keep: &Memory,
    drop: &Memory,
) -> Result<(u64, Vec<Change>), Outcome> {
    writable_records(at.store, [keep, drop])?;
    let observed = rewritable(keep, drop)?;
    let place = Place {
        env: at.env,
        sandboxed: at.sandboxed,
        cwd: at.cwd,
    };
    let lifetimes = global_lifetimes(at.env, at.store)?;
    let session = session_changes(&place, (keep, drop), (&lifetimes, at.today))?;
    Ok((observed, session))
}

fn global_lifetimes(env: &Env, store: Option<&Path>) -> Result<Lifetimes, Outcome> {
    load_for(env, store, None, Scope::Global).ok_or_else(unread_lifetimes)
}

fn unread_lifetimes() -> Outcome {
    refuse("a lifetimes setting cannot be read: check the lifetimes table of the mem.toml files")
}

/// `outcome` after what Python prints about the global lifetimes when `settle apply` loads them.
#[must_use]
pub fn with_lifetime_problems(env: &Env, store: Option<&Path>, outcome: Outcome) -> Outcome {
    match global_lifetimes(env, store) {
        Ok(lifetimes) => lifetimes.announced(outcome),
        Err(_) => outcome,
    }
}

/// `lifetimes_for(args, keep.scope)`: the settings of the kept record's scope (a project's folder for a project
/// record).
fn lifetimes_of(call: &Call, located: &Located) -> Result<Lifetimes, Outcome> {
    let keep = &located.first;
    let folder = match (keep.scope, located.root()) {
        (Scope::Project, Some(root)) => {
            let folders = Folders::new(call.env, call.sandboxed).map_err(|why| unresolved(&why))?;
            folders.memory_folder(root).ok()
        }
        _ => None,
    };
    load_for(call.env, call.store, folder.as_deref(), keep.scope).ok_or_else(unread_lifetimes)
}

/// Everything `cmd_merge` decides before its first write; `Err` is a deferral, or the refusal Python gives.
fn decide(call: &Call, drop: &str, force: bool) -> Result<Decision, Outcome> {
    let pair = locate(call, drop)?;
    let (keep, drop) = (&pair.first, &pair.second);
    let flagged = flagged_words(&keep.claim, &drop.claim);
    if !flagged.is_empty() && !force {
        return Err(refusal(
            "",
            &format!(
                "these claims differ in {}: they may be opposites or different versions; use --force to merge anyway.",
                flagged.join(", ")
            ),
        ));
    }
    let lifetimes = lifetimes_of(call, &pair)?;
    let observed = rewritable(keep, drop)?;
    let place = Place {
        env: call.env,
        sandboxed: call.sandboxed,
        cwd: call.cwd,
    };
    let session = session_changes(&place, (keep, drop), (&lifetimes, call.today))?;
    Ok(Decision {
        pair: pair.planned(call)?,
        observed,
        session,
        lifetimes,
    })
}

/// `_merge_pair`'s changes to the kept record, in Python's key order.
fn kept_changes(
    keep: &Memory,
    drop: &Memory,
    observed: u64,
    (today, session): (&str, &[Change]),
) -> Vec<Change> {
    let mut changes = vec![(
        "observed".to_owned(),
        Some(Value::Int(observed.to_string())),
    )];
    if !strip(&drop.body).is_empty() {
        let heading = format!("Merged from m:{} on {today}:", drop.handle);
        changes.push((
            "body".to_owned(),
            Some(Value::Str(with_note(&keep.body, &heading, &drop.body))),
        ));
    }
    let list =
        |entries: Vec<String>| Some(Value::List(entries.into_iter().map(Value::Str).collect()));
    changes.extend(session.iter().cloned());
    let log = merged_log(keep, drop);
    if log != keep.log {
        changes.push(("log".to_owned(), list(log)));
    }
    let versions = merged_versions(keep, drop, today);
    if !versions.is_empty() && versions != keep.versions {
        changes.push(("versions".to_owned(), list(versions)));
    }
    changes
}

/// `_merge_pair`'s writes, in Python's order: both log lines, the mark on the dropped record, the kept record.
/// `observed` and `session` (the changes of a record from a session) are decided first; `now` is the stamp `usage::utc_stamp` gives. The line it prints.
///
/// What Python's merge can raise: `OSError` and `ValueError` (reads, writes, a decode error, a frontmatter that
/// is no mapping), `yaml.YAMLError` (not a `ValueError`) and nothing else this port reaches.
///
/// # Errors
/// The failure, after the writes that came before it.
pub fn merge_pair(
    keep: &Memory,
    drop: &Memory,
    observed: u64,
    session: &[Change],
    (today, now): (&str, &str),
) -> Result<String, PairFailure> {
    let changes = kept_changes(keep, drop, observed, (today, session));
    let drop_changes = [
        (
            "status".to_owned(),
            Some(Value::Str("superseded".to_owned())),
        ),
        (
            "superseded_by".to_owned(),
            Some(Value::Str(keep.handle.clone())),
        ),
    ];
    log_before(keep, "merge", now)
        .and_then(|()| log_before(drop, "merge", now))
        .map_err(|error| of_py(&error))?;
    update(drop, today, &drop_changes)
        .and_then(|_| update(keep, today, &changes))
        .map_err(|error| of_update(&error))?;
    Ok(format!(
        "m:{}\tobserved {observed}, merged m:{}",
        keep.handle, drop.handle
    ))
}

/// The writes of `mem merge`, then the registry and the usage line.
fn apply(call: &Call, decision: &Decision) -> Outcome {
    let pair = &decision.pair;
    let now = usage::utc_stamp(call.env);
    let written = merge_pair(
        &pair.first,
        &pair.second,
        decision.observed,
        &decision.session,
        (call.today, now.as_str()),
    );
    decision
        .lifetimes
        .announced(finish(call, "merge", pair, written))
}

/// `mem merge KEEP DROP [--force]`. Nothing is written, and no lock is taken, when the answer is
/// [`Outcome::Defer`].
#[must_use]
pub fn merge(call: &Call, drop: &str, force: bool) -> Outcome {
    decided_then_locked(
        call.env,
        || decide(call, drop, force),
        |decision| apply(call, &decision),
    )
}

/// The two records of `_memory_of(args, [keep, drop])` as `mem curate apply` calls it (a command outside
/// `_GLOBAL_FLAG_COMMANDS`): `call.handle` and `drop`, or the refusal Python prints, or the deferral.
pub(super) fn curate_pair(call: &Call, drop: &str) -> Result<(Memory, Memory), Outcome> {
    let located = locate_named(call, drop, Naming::Plain)?;
    Ok((located.first, located.second))
}

/// Everything `mem merge` decides before its first write, for a call with no `--force`: `Ok` when the merge would
/// run, else the refusal Python gives or the deferral. Nothing is written and no lock is taken.
pub(super) fn merge_decided(call: &Call, drop: &str) -> Result<(), Outcome> {
    decide(call, drop, false).map(|_| ())
}
