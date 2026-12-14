//! What a record from a transcript (`--origin transcript`) adds to `mem remember` (`remember.py::
//! _remember_check_sessions`, `parents.edge_entries`, `write._standing_fields`): its sources must be session
//! entries, the edges between the projects its sessions name, and the end date, release and triage its standing
//! gives it. The sightings of an identical claim from another session are Python's (see `remember::run`).

use super::{Call, End, refused};
use crate::memories::command::lifetimes::Lifetimes;
use crate::memories::command::{Outcome, defer_unported};
use crate::memories::sightings::{
    session_like, sighting, standing as standing_of, standing_changes,
};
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
    /// The end date the standing gives; `None` when the call chose one (it is the caller's).
    pub(super) end: Option<End>,
    pub(super) released: Option<String>,
    pub(super) triage: Option<&'static str>,
}

/// The draft record `_remember_check_end` and `write._standing_fields` ask the standing of.
fn draft(call: &Call, scope: Scope, sources: &[String]) -> Memory {
    let mut draft = Memory::base(scope, "");
    draft.origin = Some("transcript");
    draft.weight = call
        .weight
        .and_then(|weight| WEIGHTS.iter().copied().find(|known| *known == weight));
    draft.sources = sources.to_vec();
    draft
}

/// `_remember_check_end`, for an end chosen by hand on a record from a transcript: refused unless its sessions
/// already establish it (`sources` as `normalized_sources` gives them, before the edges).
pub(super) fn end_refusal(
    call: &Call,
    scope: Scope,
    sources: &[String],
    lifetimes: &Lifetimes,
) -> Result<Option<Outcome>, Outcome> {
    if standing_of(&draft(call, scope, sources)) == Some("established") {
        return Ok(None);
    }
    let Some(days) = lifetimes.of("unconfirmed") else {
        return defer_unported("a record from a transcript with no life without a session");
    };
    Ok(Some(refused(
        &format!(
            "mem: an end date (--until, --valid-until, --for) is refused: the life of a record from a transcript is {days} days from the last session that showed it."
        ),
        2,
    )))
}

/// `write._standing_fields` for a record written by `remember`: its end date follows its standing, unless the call
/// chose one (`chosen`: `_remember_check_end` refused it unless the record is established).
pub(super) fn standing(
    call: &Call,
    scope: Scope,
    sources: &[String],
    (lifetimes, chosen): (&Lifetimes, bool),
) -> Result<Standing, Outcome> {
    let draft = draft(call, scope, sources);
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
        end: (!chosen).then_some(End {
            date: end,
            chosen: false,
            mark: None,
        }),
        released,
        triage,
    })
}
