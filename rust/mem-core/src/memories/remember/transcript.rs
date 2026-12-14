//! What a record from a transcript (`--origin transcript`) adds to `mem remember` (`remember.py::
//! _remember_check_sessions`, `parents.edge_entries`, `write._standing_fields`): its sources must be session
//! entries, the edges between the projects its sessions name, and the end date, release and triage its standing
//! gives it. The sightings of an identical claim from another session are Python's (see `remember::run`).

use super::{Call, End, refused};
use crate::memories::command::lifetimes::Lifetimes;
use crate::memories::command::{Outcome, defer_unported};
use crate::memories::sightings::{session_like, sighting, standing_changes};
use crate::memories::{Memory, Scope, WEIGHTS};
use crate::yaml::Value;

/// Whether the call is a record from a transcript.
pub(super) fn is_from(call: &Call) -> bool {
    call.origin == Some("transcript")
}

/// A call from a session: a transcript origin and a source that is a session entry.
pub(super) fn from_session(call: &Call) -> bool {
    is_from(call) && call.sources.iter().any(|source| sighting(source).is_some())
}

/// `_remember_same_claim`: the live memories and the lapsed ones from a transcript (active, readable, not live).
pub(super) fn with_lapsed<'a>(
    existing: &'a [Memory],
    live: &[&'a Memory],
    today: &str,
) -> Vec<&'a Memory> {
    let mut all: Vec<&Memory> = live.to_vec();
    all.extend(existing.iter().filter(|m| {
        m.error.is_none()
            && m.status == "active"
            && m.origin == Some("transcript")
            && !m.is_live(today)
    }));
    all
}

/// `_remember_check_sessions`: a source that starts like a session entry must be one. The message quotes the
/// source as Python's `repr` does, which this port writes only for plain printable text.
pub(super) fn check_sessions(call: &Call) -> Result<(), Outcome> {
    if !is_from(call) {
        return Ok(());
    }
    for source in call.sources {
        if session_like(source) && sighting(source).is_none() {
            if !source
                .bytes()
                .all(|b| (0x20..0x7f).contains(&b) && b != b'\'' && b != b'\\')
            {
                return defer_unported("a source whose Python repr this port does not write");
            }
            return Err(refused(
                &format!(
                    "mem: --source '{source}' is not a session entry: write 'session <id>' or 'session <id> project <12 hex characters>'."
                ),
                2,
            ));
        }
    }
    Ok(())
}

/// What the standing of a new record from a transcript decides.
pub(super) struct Standing {
    pub(super) end: End,
    pub(super) released: Option<String>,
    pub(super) triage: Option<&'static str>,
}

/// `write._standing_fields` for a record written by `remember`: its end date follows its standing (an end chosen
/// by hand is Python's: `_remember_check_end` refuses it unless the record is established).
pub(super) fn standing(
    call: &Call,
    scope: Scope,
    sources: &[String],
    lifetimes: &Lifetimes,
) -> Result<Standing, Outcome> {
    if call.until.is_some() || call.valid_until.is_some() || call.span.is_some() {
        return defer_unported("an end date on a record from a transcript");
    }
    let mut draft = Memory::base(scope, "");
    draft.origin = Some("transcript");
    draft.weight = call
        .weight
        .and_then(|weight| WEIGHTS.iter().copied().find(|known| *known == weight));
    draft.sources = sources.to_vec();
    let unconfirmed = lifetimes.end("unconfirmed", call.today)?;
    let mut end = None;
    let mut released = None;
    let mut triage = None;
    for (key, value) in standing_changes(
        &Memory::base(scope, ""),
        &draft,
        call.today,
        unconfirmed.as_deref(),
    ) {
        match (key.as_str(), value) {
            ("valid_until", Some(Value::Date(day))) => end = Some(day),
            ("released", Some(Value::Date(day))) => released = Some(day),
            ("triage", Some(_)) => triage = Some("pending"),
            _ => {}
        }
    }
    Ok(Standing {
        end: End {
            date: end,
            chosen: false,
            mark: None,
        },
        released,
        triage,
    })
}
