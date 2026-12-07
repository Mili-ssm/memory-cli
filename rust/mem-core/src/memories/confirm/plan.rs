//! What one `confirm` / `observe` call does to one memory, decided without touching anything
//! (`commands/memory/marks.py::_confirm_apply` and the functions it calls): the options checked in Python's order,
//! then the writes in Python's sequence (each reads the file again, never merged) and the lines to print.
//!
//! A refusal is the `Err` that carries Python's message; a call this port cannot answer exactly (a source on a
//! transcript lesson, an end date past the year 9999) is the `Err` that defers.

use super::options::{End, Options, end_choice};
use crate::memories::command::lifetimes::Lifetimes;
use crate::memories::command::{Outcome, defer, refuse};
use crate::memories::sightings::{session_key, standing, standing_changes};
use crate::memories::{MANUAL, Memory};
use crate::py::{is_space, strip};
use crate::yaml::Value;
use std::collections::HashSet;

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
    let mut end = end_choice(options, memory.kind, today, lifetimes)?;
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

/// `_confirm_check_source`, for a memory that is not from a transcript.
fn check_source(memory: &Memory, source: Option<&str>, end: &End) -> Result<(), Outcome> {
    if source.is_some_and(|source| strip(source).is_empty()) {
        return Err(refuse("--source is empty"));
    }
    if source.is_some() && memory.origin == Some("transcript") {
        return defer("a source on a transcript lesson");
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

/// `_confirm_is_counted` for a memory that is not from a transcript: the source, or the session it names, is
/// already one of the sources.
fn is_counted(memory: &Memory, source: &str) -> bool {
    let key = |text: &str| session_key(text).unwrap_or_else(|| strip(text).to_owned());
    let seen: HashSet<String> = memory.sources.iter().map(|s| key(s)).collect();
    seen.contains(&key(source))
}

/// `_confirm_counted`: the source is already counted; only `--until` or `--for` still writes.
fn counted(memory: &Memory, source: &str, end: &End, today: &str) -> Plan {
    let handle = &memory.handle;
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
    if let Some(note) = note.filter(|note| !strip(note).is_empty()) {
        let body = &memory.body;
        let head = if body.ends_with('\n') || body.is_empty() {
            body.clone()
        } else {
            format!("{body}\n")
        };
        let words: Vec<&str> = note.split(is_space).filter(|w| !w.is_empty()).collect();
        changes.push((
            "body".to_owned(),
            Some(Value::Str(format!("{head}{}\n", words.join(" ")))),
        ));
    }
    (!changes.is_empty()).then_some(changes)
}

/// `_confirm_observe` for a memory that is not from a transcript or a transcript one with no source: one more
/// observation, the renewal of its end by the lifetime of its kind, the source and the note, then `--until`/`--for`.
fn observe(
    memory: &Memory,
    options: &Options,
    end: &End,
    today: &str,
    lifetimes: &Lifetimes,
) -> Result<Plan, Outcome> {
    let observed: u64 = memory
        .observed
        .parse()
        .or_else(|_| defer("an observed count that is not a number"))?;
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
    today: &str,
) -> Result<Plan, Outcome> {
    let end = checked_end(memory, options, today, lifetimes)?;
    if options.by_owner {
        return by_owner(memory, options, &end, today, lifetimes);
    }
    check_source(memory, options.source, &end)?;
    match options.source {
        Some(source) if is_counted(memory, source) => Ok(counted(memory, source, &end, today)),
        _ => observe(memory, options, &end, today, lifetimes),
    }
}
