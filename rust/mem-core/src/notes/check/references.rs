//! Rules 10 (placeholders), 14 (handles), 15 (syntheses) and 16 (supersession) of `notes/check.py`: what notes
//! leave behind from templates and what they name (handles, `part_of`, `superseded_by`, `distinct_from`).

use super::fields::is_part_of;
use super::{Context, Problem, key_line};
use crate::notes::meta::get;
use crate::notes::resolve::handle;
use crate::notes::synthesis;
use crate::notes::{Note, Stop};
use crate::yaml::Value;
use std::collections::BTreeMap;

/// Rule 10: no `TODO(hub):` lines left in typed notes.
pub(super) fn placeholders(context: &Context, out: &mut Vec<Problem>) {
    for note in context.notes {
        for (index, line) in note.text.split('\n').enumerate() {
            if line.starts_with("TODO(hub):") {
                out.push(Problem::new(
                    &note.rel,
                    index + 1,
                    "placeholder left from the template: replace the TODO(hub): text",
                ));
            }
        }
    }
}

/// Rule 14: no two typed notes share a handle, so a handle names one note.
pub(super) fn handles(context: &Context, out: &mut Vec<Problem>) {
    let mut groups: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for note in context.notes {
        groups
            .entry(handle(&note.rel).to_owned())
            .or_default()
            .push(&note.rel);
    }
    for (name, rels) in groups.iter().filter(|(_, rels)| rels.len() > 1) {
        for rel in rels {
            let others: Vec<&str> = rels.iter().copied().filter(|r| r != rel).collect();
            out.push(Problem::new(
                *rel,
                1,
                format!(
                    "handle \"{name}\" is also used by {}: rename one so a handle names one note",
                    others.join(", ")
                ),
            ));
        }
    }
}

/// A note's metadata when it was read and is a mapping.
fn readable(note: &Note) -> Option<&Value> {
    (note.error.is_none() && matches!(note.meta, Value::Map(_))).then_some(&note.meta)
}

/// Rule 15 for a synthesis that loads cleanly: `part_of` names an existing section, every topic is known, no
/// section handle repeats. The `Sources:` rules and the summary rule find nothing here: a part or summary that
/// would give a problem, or a note that names a successor while a synthesis has parts, is left to Python.
///
/// # Errors
/// [`Stop::Unsupported`] for a synthesis that does not load cleanly or whose sections hold a problem.
pub(super) fn syntheses(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    let mut loaded = Vec::new();
    for entry in synthesis::entries(context.root).map_err(|_| Stop::Unsupported)? {
        match entry {
            synthesis::Entry::Loaded(found) => loaded.push(found),
            synthesis::Entry::Broken { rel, error, .. } => out.push(Problem::new(
                &rel,
                1,
                format!(
                    "synthesis cannot be parsed ({error}): fix the frontmatter and start the body with `## Summary`"
                ),
            )),
        }
    }
    for note in context.notes {
        if let Some(meta) = readable(note)
            && let Some(Value::Str(part)) = get(meta, "part_of")
            && is_part_of(part)
            && let Some(message) = part_of_message(part, &loaded)
        {
            out.push(Problem::new(
                &note.rel,
                key_line(&note.text, "part_of"),
                message,
            ));
        }
    }
    let names_successor = context.notes.iter().any(|note| {
        readable(note).is_some_and(|meta| matches!(get(meta, "superseded_by"), Some(Value::Str(_))))
    });
    for found in &loaded {
        synthesis_problems(context, found, names_successor, out)?;
    }
    Ok(())
}

/// `_part_of_problem`'s text for a `part_of` that names no synthesis section.
fn part_of_message(part: &str, loaded: &[synthesis::Loaded]) -> Option<String> {
    let (name, section) = part.split_once('#').unwrap_or((part, ""));
    let Some(found) = loaded.iter().find(|found| found.handle == name) else {
        return Some(format!(
            "part_of names s:{name}, which does not exist: fix or remove part_of"
        ));
    };
    (!found.sections.iter().any(|part| part.handle == section)).then(|| {
        format!(
            "part_of names the section {section} of s:{name}, which does not exist: fix or remove part_of"
        )
    })
}

/// `_synthesis_problems` of a synthesis that loads.
fn synthesis_problems(
    context: &Context,
    found: &synthesis::Loaded,
    names_successor: bool,
    out: &mut Vec<Problem>,
) -> Result<(), Stop> {
    if let Some(topics) = context.topics {
        for topic in found.topics.iter().filter(|t| !topics.contains(t)) {
            out.push(Problem::new(
                &found.rel,
                1,
                format!("unknown topic '{topic}': use an id from topics.yaml or add it there"),
            ));
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for section in &found.sections {
        if seen.contains(&section.handle.as_str()) {
            out.push(Problem::new(
                &found.rel,
                section.line,
                format!(
                    "repeated section handle \"{}\": rename one heading",
                    section.handle
                ),
            ));
        }
        seen.push(&section.handle);
        let clean = if synthesis::is_summary(&section.handle) {
            synthesis::summary_is_clean(&section.text)
        } else {
            !names_successor && synthesis::part_is_clean(context.root, &section.text)
        };
        if !clean {
            return Err(Stop::Unsupported);
        }
    }
    Ok(())
}

/// Rule 16: `superseded_by` and `distinct_from` name notes that exist.
pub(super) fn supersession(context: &Context, out: &mut Vec<Problem>) {
    let known: Vec<&str> = context.notes.iter().map(|n| handle(&n.rel)).collect();
    for note in context.notes {
        let Some(meta) = readable(note) else {
            continue;
        };
        let mut named: Vec<(&str, &str)> = Vec::new();
        if let Some(Value::Str(value)) = get(meta, "superseded_by") {
            named.push(("superseded_by", value));
        }
        if let Some(Value::List(items)) = get(meta, "distinct_from") {
            named.extend(items.iter().filter_map(|h| match h {
                Value::Str(value) => Some(("distinct_from", value.as_str())),
                _ => None,
            }));
        }
        for (field, value) in named {
            if !known.contains(&value) {
                out.push(Problem::new(
                    &note.rel,
                    key_line(&note.text, field),
                    format!("{field} names {value}, which is not a note: fix or remove {field}"),
                ));
            }
        }
    }
}
