//! A claim a record from a transcript already holds, shown again by a session (`remember.py::_add_sightings`):
//! the session goes onto the existing record as a sighting, or its case onto a session already counted, and the
//! call ends with exit 3 as a duplicate does. Decided without touching anything ([`plan`]), written under the
//! lock ([`Again::carry_out`]).
//!
//! Several session entries are taken one by one, each on the record as the one before left it.

use super::{Call, transcript};
use crate::memories::command::lifetimes::Lifetimes;
use crate::memories::command::{Outcome, done, refuse};
use crate::memories::confirm::{Options, sighting_write};
use crate::memories::edges::{Place, edge_entries};
use crate::memories::load::read;
use crate::memories::search::Folders;
use crate::memories::sightings::{
    counted, has_case, log_with, session_key, sighting, sighting_entry,
};
use crate::memories::{Memory, log_before, update};
use crate::usage;
use crate::yaml::Value;
use std::fmt::Write as _;

/// What the call does to the record.
enum Step {
    /// The session was counted and the call asks for no new case.
    Counted,
    /// The session was counted and `--outcome` is a case it lacks: the new log.
    Case { outcome: String, log: Vec<String> },
    /// A session the record lacks, or lacked with its project: the frontmatter changes.
    Sighting(Vec<(String, Option<Value>)>),
}

/// The decision: the record and the session entries.
pub(super) struct Again {
    target: Memory,
    entries: Vec<String>,
}

/// `_add_sightings`' decision; `None` when Python leaves the call to the duplicate refusal (no record from a
/// transcript among `same`, a call that is not from a transcript, no session entry in its sources).
///
/// # Errors
/// The refusal of what the first session entry cannot do.
pub(super) fn plan(
    call: &Call,
    lifetimes: &Lifetimes,
    folders: &Folders,
    same: &[&Memory],
) -> Result<Option<Again>, Outcome> {
    let entries: Vec<String> = call
        .sources
        .iter()
        .filter_map(|source| sighting(source))
        .map(|(session, project)| sighting_entry(&session, project.as_deref()))
        .collect();
    let target = same.iter().find(|m| m.origin == Some("transcript"));
    let (Some(target), true, false) = (target, transcript::is_from(call), entries.is_empty())
    else {
        return Ok(None);
    };
    let target = (*target).clone();
    // the first pass is decided before any write: what it refuses, the call refuses
    step(call, lifetimes, folders, &target, &entries[0])?;
    Ok(Some(Again { target, entries }))
}

/// What one session entry does to the record.
fn step(
    call: &Call,
    lifetimes: &Lifetimes,
    folders: &Folders,
    target: &Memory,
    entry: &str,
) -> Result<Step, Outcome> {
    if counted(target, entry) {
        // `explicit and sid and not has_case`: `log_with` is `None` exactly when the record has the case
        return Ok(match (call.outcome, session_key(entry)) {
            (Some(outcome), Some(sid)) if !has_case(target, &sid, outcome) => {
                let on = call.seen_on.unwrap_or(call.today);
                let log = log_with(target, &sid, on, outcome).unwrap_or_default();
                Step::Case {
                    outcome: outcome.to_owned(),
                    log,
                }
            }
            _ => Step::Counted,
        });
    }
    let place = Place {
        env: call.env,
        sandboxed: call.sandboxed,
        cwd: call.cwd,
    };
    let edges = |sources: &[String]| edge_entries(&place, folders, sources);
    let options = Options {
        until: None,
        span: None,
        source: Some(entry),
        note: None,
        outcome: call.outcome,
        seen_on: call.seen_on,
        by_owner: false,
    };
    Ok(Step::Sighting(sighting_write(
        target,
        &options,
        call.today,
        (lifetimes, &edges),
    )?))
}

impl Again {
    /// The writes and the lines Python prints, under the lock.
    pub(super) fn carry_out(
        self,
        call: &Call,
        lifetimes: &Lifetimes,
        folders: &Folders,
    ) -> Outcome {
        let Self {
            mut target,
            entries,
        } = self;
        let handle = target.handle.clone();
        let mut said = String::new();
        let (mut added, mut cased) = (false, false);
        for entry in &entries {
            let changes = match step(call, lifetimes, folders, &target, entry) {
                Err(failed) => return failed,
                Ok(Step::Counted) => {
                    let _ = writeln!(said, "mem: {entry} is already counted for m:{handle}.");
                    continue;
                }
                Ok(Step::Case { outcome, log }) => {
                    let _ = writeln!(
                        said,
                        "mem: {entry} is already counted for m:{handle}.\nmem: case {outcome} added to m:{handle}."
                    );
                    cased = true;
                    let strings = log.into_iter().map(Value::Str).collect();
                    vec![("log".to_owned(), Some(Value::List(strings)))]
                }
                Ok(Step::Sighting(changes)) => {
                    let _ = writeln!(said, "mem: {entry} added to m:{handle}.");
                    added = true;
                    changes
                }
            };
            let written = log_before(&target, "confirm", &usage::utc_stamp(call.env))
                .map_err(|error| error.message)
                .and_then(|()| {
                    update(&target, call.today, &changes)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                });
            if let Err(message) = written {
                return refuse(&message);
            }
            if let Some(path) = &target.path {
                target = read(path, target.scope, &handle);
            }
        }
        let word = if added {
            "sighting"
        } else if cased {
            "case"
        } else {
            "already counted"
        };
        done(format!("m:{handle}\t{word}\n"), said, 3)
    }
}
