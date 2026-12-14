//! A claim a record from a transcript already holds, shown again by a session (`remember.py::_add_sightings`):
//! the session goes onto the existing record as a sighting, or its case onto a session already counted, and the
//! call ends with exit 3 as a duplicate does. Decided without touching anything ([`plan`]), written under the
//! lock ([`Again::carry_out`]).
//!
//! One session entry per call is native. Python loops over the entries and each pass reads the file the pass
//! before wrote, so several entries go to Python.

use super::{Call, transcript};
use crate::memories::command::lifetimes::Lifetimes;
use crate::memories::command::{Outcome, defer_unported, done, refuse};
use crate::memories::confirm::{Options, sighting_write};
use crate::memories::search::Folders;
use crate::memories::sightings::{
    Place, counted, edge_entries, has_case, log_with, session_key, sighting, sighting_entry,
};
use crate::memories::{Memory, log_before, update};
use crate::usage;
use crate::yaml::Value;

/// What the call does to the record.
enum Step {
    /// The session was counted and the call asks for no new case.
    Counted,
    /// The session was counted and `--outcome` is a case it lacks: the new log.
    Case { outcome: String, log: Vec<String> },
    /// A session the record lacks, or lacked with its project: the frontmatter changes.
    Sighting(Vec<(String, Option<Value>)>),
}

/// The decision: the record, the entry and the step.
pub(super) struct Again {
    target: Memory,
    entry: String,
    step: Step,
}

/// `_add_sightings`' decision; `None` when Python leaves the call to the duplicate refusal (no record from a
/// transcript among `same`, a call that is not from a transcript, no session entry in its sources).
///
/// # Errors
/// The deferral of a call this port does not answer.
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
    let [entry] = entries.as_slice() else {
        return defer_unported("several sessions shown again by one call");
    };
    let target = (*target).clone();
    let step = if counted(&target, entry) {
        // `explicit and sid and not has_case`: `log_with` is `None` exactly when the record has the case
        match (call.outcome, session_key(entry)) {
            (Some(outcome), Some(sid)) if !has_case(&target, &sid, outcome) => {
                let on = call.seen_on.unwrap_or(call.today);
                let log = log_with(&target, &sid, on, outcome).unwrap_or_default();
                Step::Case {
                    outcome: outcome.to_owned(),
                    log,
                }
            }
            _ => Step::Counted,
        }
    } else {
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
        Step::Sighting(sighting_write(
            &target,
            &options,
            call.today,
            (lifetimes, &edges),
        )?)
    };
    Ok(Some(Again {
        target,
        entry: entry.clone(),
        step,
    }))
}

impl Again {
    /// The writes and the lines Python prints, under the lock.
    pub(super) fn carry_out(self, call: &Call) -> Outcome {
        let Self {
            target,
            entry,
            step,
        } = self;
        let handle = &target.handle;
        let (changes, said, word) = match step {
            Step::Counted => {
                let said = format!("mem: {entry} is already counted for m:{handle}.\n");
                return done(format!("m:{handle}\talready counted\n"), said, 3);
            }
            Step::Case { outcome, log } => {
                let strings = log.into_iter().map(Value::Str).collect();
                let said = format!(
                    "mem: {entry} is already counted for m:{handle}.\nmem: case {outcome} added to m:{handle}.\n"
                );
                (
                    vec![("log".to_owned(), Some(Value::List(strings)))],
                    said,
                    "case",
                )
            }
            Step::Sighting(changes) => (
                changes,
                format!("mem: {entry} added to m:{handle}.\n"),
                "sighting",
            ),
        };
        let written = log_before(&target, "confirm", &usage::utc_stamp(call.env))
            .map_err(|error| error.message)
            .and_then(|()| {
                update(&target, call.today, &changes)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            });
        match written {
            Ok(()) => done(format!("m:{handle}\t{word}\n"), said, 3),
            Err(message) => refuse(&message),
        }
    }
}
