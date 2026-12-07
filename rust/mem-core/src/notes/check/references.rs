//! Rules 10 (placeholders), 14 (handles), 15 (syntheses) and 16 (supersession) of `notes/check.py`: what notes
//! leave behind from templates and what they name (handles, `part_of`, `superseded_by`, `distinct_from`).

use super::fields::is_part_of;
use super::{Context, Problem, key_line};
use crate::files;
use crate::notes::meta::get;
use crate::notes::resolve::handle;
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

/// Rule 15 with no synthesis in the store: a `part_of` names a synthesis that does not exist.
///
/// # Errors
/// [`Stop::Unsupported`] when `syntheses/` holds a file: its checks are left to Python.
pub(super) fn syntheses(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    let folder = context.root.join("syntheses");
    if files::is_dir(&folder) && !files::glob_suffix(&folder, ".md").is_empty() {
        return Err(Stop::Unsupported);
    }
    for note in context.notes {
        if let Some(meta) = readable(note)
            && let Some(Value::Str(part)) = get(meta, "part_of")
            && is_part_of(part)
        {
            let name = part.split('#').next().unwrap_or_default();
            out.push(Problem::new(
                &note.rel,
                key_line(&note.text, "part_of"),
                format!("part_of names s:{name}, which does not exist: fix or remove part_of"),
            ));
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
