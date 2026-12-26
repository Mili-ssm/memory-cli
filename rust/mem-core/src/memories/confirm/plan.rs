//! What one `confirm` / `observe` call does to one memory, decided without touching anything
//! (`commands/memory/marks.py::_confirm_apply` and the functions it calls): the options checked in Python's order,
//! then the writes in Python's sequence (each reads the file again, never merged) and the lines to print.
//!
//! A refusal is the `Err` that carries Python's message; a call this port cannot answer exactly (an end date past
//! the year 9999) is the `Err` that defers.

use super::options::Options;
use crate::memories::command::end::{End, end_choice};
use crate::memories::command::lifetimes::Lifetimes;
use crate::memories::command::unwritable;
use crate::memories::command::{Outcome, refuse};
use crate::memories::sightings::{
    counted as sighting_counted, log_with, normalized_sources, session_key, sessions, sighting,
    sighting_entry, standing, standing_changes,
};
use crate::memories::{MANUAL, Memory};
use crate::py::repr::repr_str;
use crate::py::{squash, strip};
use crate::yaml::Value;
use std::collections::HashSet;

/// The edge entries the sources of a transcript record lack (`parents.edge_entries`), read from the machine.
pub(super) type Edges<'a> = &'a dyn Fn(&[String]) -> Result<Vec<String>, Outcome>;

/// One frontmatter write: the keys in order, `None` removing the key.
pub(super) type Write = Vec<(String, Option<Value>)>;

/// The line the command prints.
pub(super) enum Report {
    /// `m:<handle>\tobserved <n>` from the memory as the last write left it, and the manual-end note unless an end
    /// was chosen.
    Observed {
        end_chosen: bool,
    },
    Lines(Vec<String>),
}

pub(super) struct Plan {
    /// `log_before` runs ahead of the first write.
    pub(super) log: bool,
    pub(super) writes: Vec<Write>,
    pub(super) report: Report,
    /// The call changed nothing the memory did not have already: exit 3.
    pub(super) repeated: bool,
}

/// `_manual_end_note`: why a memory stays hidden, one line.
pub(super) fn manual_end_note(m: &Memory, today: &str, end_chosen: bool) -> Option<String> {
    let end = m.valid_until.as_deref()?;
    (m.valid_until_set == Some(MANUAL) && !end_chosen && end < today).then(|| {
        format!(
            "m:{}\tits end date {end} is manual, so it stays past: set a new one with --for or --until",
            m.handle
        )
    })
}

fn date(day: &str) -> Value {
    Value::Date(day.to_owned())
}

/// The end `--for default` means for a transcript lesson: its standing rule, not the lifetime of its kind.
fn standing_end(memory: &Memory, today: &str, lifetimes: &Lifetimes) -> Result<End, Outcome> {
    let after = Memory {
        valid_until_set: None,
        ..memory.clone()
    };
    let unconfirmed = lifetimes.end("unconfirmed", today)?;
    let changes = standing_changes(memory, &after, today, unconfirmed.as_deref());
    let end = changes.into_iter().find_map(|(key, value)| {
        (key == "valid_until").then_some(match value {
            Some(Value::Date(day)) => Some(day),
            _ => None,
        })
    });
    Ok(End {
        chosen: true,
        date: end.flatten(),
        mark: None,
    })
}

/// `_confirm_options`, the part that reads the call: the end, and the flags that need `--source`.
fn checked_end(
    memory: &Memory,
    options: &Options,
    today: &str,
    lifetimes: &Lifetimes,
) -> Result<End, Outcome> {
    let mut end = end_choice(options.end_flags(), memory.kind, today, lifetimes)?;
    if memory.origin == Some("transcript") && options.span == Some("default") {
        end = standing_end(memory, today, lifetimes)?;
    }
    if options.source.is_none() {
        if options.note.is_some_and(|note| !note.is_empty()) {
            return Err(refuse("--note needs --source"));
        }
        if options.outcome.is_some() || options.seen_on.is_some() {
            return Err(refuse("--outcome and --seen-on need --source"));
        }
    }
    if options.seen_on.is_some_and(|day| day > today) {
        return Err(refuse("--seen-on cannot be later than today"));
    }
    Ok(end)
}

/// `_confirm_by_owner`: the owner confirms a lesson captured from a transcript.
fn by_owner(
    memory: &Memory,
    options: &Options,
    end: &End,
    today: &str,
    lifetimes: &Lifetimes,
) -> Result<Plan, Outcome> {
    if options.source.is_some() || end.chosen {
        return Err(refuse(
            "--by-owner stands alone: it takes no --source, --until or --for",
        ));
    }
    let handle = &memory.handle;
    if memory.origin != Some("transcript") {
        return Err(refuse(&format!(
            "m:{handle} is not from a transcript: the owner's confirmation applies to a lesson captured from one"
        )));
    }
    if memory.status != "active" {
        return Err(refuse(&format!(
            "m:{handle} is {}: the owner confirms only an active memory",
            memory.status
        )));
    }
    if memory.owner_confirmed.is_some() {
        return Ok(Plan {
            log: false,
            writes: Vec::new(),
            report: Report::Lines(vec![format!(
                "m:{handle}\talready confirmed by the owner: nothing changed"
            )]),
            repeated: true,
        });
    }
    let after = Memory {
        owner_confirmed: Some(today.to_owned()),
        ..memory.clone()
    };
    let unconfirmed = lifetimes.end("unconfirmed", today)?;
    let mut changes = vec![("owner_confirmed".to_owned(), Some(date(today)))];
    changes.extend(standing_changes(
        memory,
        &after,
        today,
        unconfirmed.as_deref(),
    ));
    let mut lines = vec![format!("m:{handle}\tconfirmed by the owner")];
    lines.extend(manual_end_note(memory, today, false));
    Ok(Plan {
        log: true,
        writes: vec![changes],
        report: Report::Lines(lines),
        repeated: false,
    })
}

/// `_confirm_check_source`.
fn check_source(memory: &Memory, source: Option<&str>, end: &End) -> Result<(), Outcome> {
    if source.is_some_and(|source| strip(source).is_empty()) {
        return Err(refuse("--source is empty"));
    }
    if let Some(source) = source
        && memory.origin == Some("transcript")
        && session_key(source).is_none()
    {
        let mut text = String::new();
        repr_str(&mut text, source);
        return Err(refuse(&format!(
            "--source takes a session ('session <id>'), not {text}"
        )));
    }
    if end.chosen && standing(memory) == Some("unconfirmed") {
        return Err(refuse(
            "a record from a transcript is confirmed only by another session showing it: use --source 'session <id>', not --until or --for",
        ));
    }
    if source.is_some() && memory.status != "active" {
        return Err(refuse(&format!(
            "m:{} is {}: a source is added only to an active memory",
            memory.handle, memory.status
        )));
    }
    Ok(())
}

/// `_confirm_is_counted`: the source, or the session it names, is already one of the sources (a transcript
/// lesson counts a session once, with its project when it has one).
fn is_counted(memory: &Memory, source: &str) -> bool {
    if memory.origin == Some("transcript") {
        return sighting_counted(memory, source);
    }
    let key = |text: &str| session_key(text).unwrap_or_else(|| strip(text).to_owned());
    let seen: HashSet<String> = memory.sources.iter().map(|s| key(s)).collect();
    seen.contains(&key(source))
}

/// `_confirm_add_case`: a counted session gets the case `--outcome` asks for, then `--until` or `--for`.
fn added_case(memory: &Memory, outcome: &str, log: Vec<String>, end: &End, today: &str) -> Plan {
    let handle = &memory.handle;
    let case = vec![("log".to_owned(), Some(Value::List(strings(log))))];
    if !end.chosen {
        let mut lines = vec![format!("m:{handle}\tcase {outcome} added")];
        lines.extend(manual_end_note(memory, today, false));
        return Plan {
            log: true,
            writes: vec![case],
            report: Report::Lines(lines),
            repeated: false,
        };
    }
    Plan {
        log: true,
        writes: vec![case, end.changes()],
        report: Report::Lines(vec![format!(
            "m:{handle}\tcase {outcome} added; {}",
            end.text()
        )]),
        repeated: false,
    }
}

fn strings(entries: Vec<String>) -> Vec<Value> {
    entries.into_iter().map(Value::Str).collect()
}

/// `_confirm_counted`: the source is already counted; only `--until` or `--for` still writes.
fn counted(memory: &Memory, options: &Options, end: &End, today: &str) -> Plan {
    let handle = &memory.handle;
    let source = options.source.unwrap_or_default();
    if let (Some(outcome), Some(key)) = (options.outcome, session_key(source))
        && memory.origin == Some("transcript")
        && let Some(log) = log_with(memory, &key, options.seen_on.unwrap_or(today), outcome)
    {
        return added_case(memory, outcome, log, end, today);
    }
    if !end.chosen {
        let mut lines = vec![format!(
            "m:{handle}\t{source} is already a source: nothing changed"
        )];
        lines.extend(manual_end_note(memory, today, false));
        return Plan {
            log: false,
            writes: Vec::new(),
            report: Report::Lines(lines),
            repeated: true,
        };
    }
    Plan {
        log: true,
        writes: vec![end.changes()],
        report: Report::Lines(vec![format!(
            "m:{handle}\t{source} is already a source; {}",
            end.text()
        )]),
        repeated: true,
    }
}

/// `_add_plain_source`: the source appended once, the note (its white space collapsed) added to the body.
fn plain_source(memory: &Memory, source: &str, note: Option<&str>) -> Option<Write> {
    let mut changes = Write::new();
    if !memory.sources.iter().any(|known| known == source) {
        let sources = memory
            .sources
            .iter()
            .map(String::as_str)
            .chain([source])
            .map(|text| Value::Str(text.to_owned()))
            .collect();
        changes.push(("sources".to_owned(), Some(Value::List(sources))));
    }
    changes.extend(noted_body(memory, note));
    (!changes.is_empty()).then_some(changes)
}

/// `_noted_body`: the `body` change that appends the note, its white space collapsed; none without a note.
fn noted_body(memory: &Memory, note: Option<&str>) -> Option<(String, Option<Value>)> {
    let note = note.filter(|note| !strip(note).is_empty())?;
    let body = &memory.body;
    let head = if body.ends_with('\n') || body.is_empty() {
        body.clone()
    } else {
        format!("{body}\n")
    };
    Some((
        "body".to_owned(),
        Some(Value::Str(format!("{head}{}\n", squash(note)))),
    ))
}

/// The refusal for a record whose `observed` is not a count.
fn uncounted(memory: &Memory) -> Outcome {
    unwritable(memory, &"observed is not a number")
}

/// `add_sighting` for a session not counted yet (`_confirm_observe` of a transcript lesson with a source): the
/// case, the source (with its project when it names one), the count when the session is new, the edges and the
/// standing, in one write, then `--until` or `--for`.
pub(in crate::memories) fn sighting_write(
    memory: &Memory,
    options: &Options,
    today: &str,
    (lifetimes, edges): (&Lifetimes, Edges),
) -> Result<Write, Outcome> {
    let Some((key, project)) = options.source.and_then(sighting) else {
        return Err(refuse(
            "--source is not a session entry: write 'session <id>'",
        ));
    };
    let outcome = options.outcome.unwrap_or("seen");
    let mut changes = Write::new();
    if let Some(log) = log_with(memory, &key, options.seen_on.unwrap_or(today), outcome) {
        changes.push(("log".to_owned(), Some(Value::List(strings(log)))));
    }
    let mut sources = if sessions(memory).contains(&key) {
        let entry = sighting_entry(&key, project.as_deref());
        let held: Vec<String> = memory
            .sources
            .iter()
            .map(|source| match sighting(source) {
                Some((session, _)) if session == key => entry.clone(),
                _ => source.clone(),
            })
            .collect();
        normalized_sources(&held.iter().map(String::as_str).collect::<Vec<_>>())
    } else {
        let observed: u64 = memory.observed.parse().map_err(|_| uncounted(memory))?;
        // `renewed` asks for the end first: past the year 9999 Python raises, whatever the memory is
        lifetimes.end(memory.kind, today)?;
        changes.push((
            "observed".to_owned(),
            Some(Value::Int((observed + 1).to_string())),
        ));
        changes.push(("last_observed".to_owned(), Some(date(today))));
        changes.extend(noted_body(memory, options.note));
        let mut sources = memory.sources.clone();
        sources.push(sighting_entry(&key, project.as_deref()));
        sources
    };
    sources.extend(edges(&sources)?);
    let after = Memory {
        sources: sources.clone(),
        ..memory.clone()
    };
    changes.push(("sources".to_owned(), Some(Value::List(strings(sources)))));
    let unconfirmed = lifetimes.end("unconfirmed", today)?;
    changes.extend(standing_changes(
        memory,
        &after,
        today,
        unconfirmed.as_deref(),
    ));
    Ok(changes)
}

/// `_confirm_observe`: one more observation, the renewal of its end by the lifetime of its kind, the source and
/// the note, then `--until`/`--for`; a source on a transcript lesson is a sighting of its session.
fn observe(
    memory: &Memory,
    options: &Options,
    end: &End,
    today: &str,
    (lifetimes, edges): (&Lifetimes, Edges),
) -> Result<Plan, Outcome> {
    if options.source.is_some() && memory.origin == Some("transcript") {
        let mut writes = vec![sighting_write(memory, options, today, (lifetimes, edges))?];
        if end.chosen {
            writes.push(end.changes());
        }
        return Ok(Plan {
            log: true,
            writes,
            report: Report::Observed {
                end_chosen: end.chosen,
            },
            repeated: false,
        });
    }
    let observed: u64 = memory.observed.parse().map_err(|_| uncounted(memory))?;
    // `renewed` asks for the end first: past the year 9999 Python raises, whatever the memory is
    let renewal = lifetimes.end(memory.kind, today)?;
    let mut first = vec![
        (
            "observed".to_owned(),
            Some(Value::Int((observed + 1).to_string())),
        ),
        ("last_observed".to_owned(), Some(date(today))),
    ];
    // `renewed`: a date or a "no date" chosen by hand and a transcript record are never renewed by the kind
    if memory.valid_until_set != Some(MANUAL)
        && memory.origin != Some("transcript")
        && let Some(renewed) = renewal
        && memory
            .valid_until
            .as_deref()
            .is_none_or(|current| current < renewed.as_str())
    {
        first.push(("valid_until".to_owned(), Some(date(&renewed))));
    }
    let mut writes = vec![first];
    if let Some(source) = options.source {
        writes.extend(plain_source(memory, strip(source), options.note));
    }
    let end_chosen = end.chosen;
    if end_chosen {
        writes.push(end.changes());
    }
    Ok(Plan {
        log: true,
        writes,
        report: Report::Observed { end_chosen },
        repeated: false,
    })
}

/// `_confirm_apply`.
pub(super) fn plan(
    memory: &Memory,
    options: &Options,
    lifetimes: &Lifetimes,
    edges: Edges,
    today: &str,
) -> Result<Plan, Outcome> {
    let end = checked_end(memory, options, today, lifetimes)?;
    if options.by_owner {
        return by_owner(memory, options, &end, today, lifetimes);
    }
    check_source(memory, options.source, &end)?;
    match options.source {
        Some(source) if is_counted(memory, source) => Ok(counted(memory, options, &end, today)),
        _ => observe(memory, options, &end, today, (lifetimes, edges)),
    }
}
