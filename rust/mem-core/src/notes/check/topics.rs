//! Rules 4 (topics used by notes) and 5 (the topics file) of `notes/check.py`.

use super::{Context, Problem, key_line, starts_key};
use crate::notes::discover::read_text;
use crate::notes::meta::get;
use crate::notes::topics::Topics;
use crate::notes::{Note, Stop};
use crate::yaml::python::str_of;
use crate::yaml::{self, Profile, Value};
use regex::Regex;
use std::sync::LazyLock;

static TOPIC_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\A[a-z][a-z0-9]*(-[a-z0-9]+)*\z").expect("a valid pattern"));

fn note_problems(note: &Note, listed: &[Value], topics: &Topics, out: &mut Vec<Problem>) {
    let line = key_line(&note.text, "topics");
    if listed.is_empty() {
        out.push(Problem::new(
            &note.rel,
            line,
            "at least one topic is required: list a topic id from topics.yaml",
        ));
    }
    let names: Vec<&str> = listed
        .iter()
        .filter_map(|t| match t {
            Value::Str(s) => Some(s.as_str()),
            _ => None,
        })
        .collect();
    for topic in &names {
        if !topics.contains(topic) {
            out.push(Problem::new(
                &note.rel,
                line,
                format!("unknown topic '{topic}': use an id from topics.yaml or add it there"),
            ));
            continue;
        }
        for ancestor in topics.ancestors(topic) {
            if !names.contains(&ancestor) {
                out.push(Problem::new(
                    &note.rel,
                    line,
                    format!(
                        "missing ancestor '{ancestor}' of '{topic}': add '{ancestor}' to topics"
                    ),
                ));
            }
        }
    }
}

/// Rule 4: topics exist, are listed with every ancestor, and are not empty.
pub(super) fn used(context: &Context, out: &mut Vec<Problem>) {
    let Some(topics) = context.topics else {
        return;
    };
    for note in context.notes {
        if let Some(Value::List(listed)) = get(&note.meta, "topics") {
            note_problems(note, listed, topics, out);
        }
    }
}

/// The first line of `text` where `id` starts a key, else 1 (`_topic_line`).
fn topic_line(text: &str, id: &str) -> usize {
    text.split('\n')
        .position(|line| starts_key(line, id))
        .map_or(1, |i| i + 1)
}

fn bad(text: &str, id: &str, why: &str, fix: &str) -> Problem {
    Problem::new(
        "topics.yaml",
        topic_line(text, id),
        format!("invalid topics file entry '{id}' ({why}): {fix}"),
    )
}

fn entry_problems(id: &str, entry: &Value, topics: &Topics, text: &str, out: &mut Vec<Problem>) {
    if !TOPIC_ID.is_match(id) {
        out.push(bad(
            text,
            id,
            "not a valid id",
            "use lowercase words with hyphens, starting with a letter",
        ));
        return;
    }
    if id == "general" {
        out.push(Problem::new(
            "topics.yaml",
            topic_line(text, id),
            format!(
                "topic id '{id}' is reserved (it is the fallback heading of domain indexes): rename it"
            ),
        ));
        return;
    }
    let Value::Map(pairs) = entry else {
        out.push(bad(
            text,
            id,
            "not a mapping",
            "write it as {parent: ..., description: ...} or {}",
        ));
        return;
    };
    for (key, _) in pairs {
        if !matches!(key, Value::Str(k) if k == "parent" || k == "description") {
            out.push(bad(
                text,
                id,
                &format!("unknown field '{}'", str_of(key)),
                "keep only parent and description",
            ));
        }
    }
    if let Some(description) = get(entry, "description")
        && !matches!(description, Value::Str(_))
    {
        out.push(bad(
            text,
            id,
            "description is not a string",
            "write a one-line description",
        ));
    }
    match get(entry, "parent") {
        Some(Value::Str(parent)) if !topics.contains(parent) => out.push(Problem::new(
            "topics.yaml",
            topic_line(text, id),
            format!(
                "unknown parent '{parent}' of '{id}': add '{parent}' or point parent at an existing topic"
            ),
        )),
        Some(Value::Str(_)) | None => {}
        Some(_) => out.push(bad(
            text,
            id,
            "parent is not a string",
            "set parent to an existing topic id",
        )),
    }
}

fn cycle_problems(topics: &Topics, text: &str, out: &mut Vec<Problem>) {
    for id in topics.ids() {
        let mut seen: Vec<&str> = Vec::new();
        let mut current = topics.parent(id);
        while let Some(parent) = current {
            if seen.contains(&parent) {
                break;
            }
            if parent == id {
                out.push(Problem::new(
                    "topics.yaml",
                    topic_line(text, id),
                    format!("cycle through '{id}': break the parent chain"),
                ));
                break;
            }
            seen.push(parent);
            current = topics.parent(parent);
        }
    }
}

/// Rule 5: `topics.yaml` follows the spec (5.6).
pub(super) fn file(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    let Some(topics) = context.topics else {
        return Ok(());
    };
    let text = read_text(&context.root.join("topics.yaml")).map_err(|_| Stop::Unsupported)?;
    let Ok(Value::Map(entries)) = yaml::load(&text, Profile::Hub) else {
        return Err(Stop::Unsupported);
    };
    for (key, entry) in &entries {
        let Value::Str(id) = key else {
            return Err(Stop::Unsupported);
        };
        entry_problems(id, entry, topics, &text, out);
    }
    cycle_problems(topics, &text, out);
    Ok(())
}
