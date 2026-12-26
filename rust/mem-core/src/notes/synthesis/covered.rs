//! The topics the syntheses of a store cover (`syntheses.document.load` and `load_one`, as far as a new synthesis
//! needs them): a file that loads cleanly gives its topics; a file Python loads with an error is skipped by the
//! caller (`covered_by`) when the error is one this reader can tell for certain (no frontmatter, a field that is
//! not valid, no `## Summary` first); any other file this reader cannot judge the same way is [`Unjudged`], and
//! the command goes to Python.

use super::super::meta::get;
use super::headings::{handle_of, headings};
use crate::files;
use crate::frontmatter;
use crate::py;
use crate::yaml::{self, Profile, Value};
use std::path::Path;

/// A synthesis file this port does not read as Python does.
#[derive(Debug, PartialEq, Eq)]
pub struct Unjudged;

/// The topics a synthesis covers, with its handle (the file name without `.md`).
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Covering {
    pub handle: String,
    pub topics: Vec<String>,
}

/// The topics of each synthesis that loads in `folder`, by handle (a folder that is not there has none).
pub(super) fn covered_by(folder: &Path) -> Result<Vec<Covering>, Unjudged> {
    if !files::is_dir(folder) {
        return Ok(Vec::new());
    }
    let entries = std::fs::read_dir(folder).map_err(|_| Unjudged)?;
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| Unjudged)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or(Unjudged)?;
        if is_markdown(name) && files::is_file(&entry.path()) {
            let bytes = std::fs::read(entry.path()).map_err(|_| Unjudged)?;
            let text = String::from_utf8(bytes).map_err(|_| Unjudged)?;
            if let Some(topics) = covering(&text)? {
                found.push(Covering {
                    handle: name[..name.len() - ".md".len()].to_owned(),
                    topics,
                });
            }
        }
    }
    found.sort_by(|a, b| a.handle.cmp(&b.handle));
    Ok(found)
}

/// The topics of a synthesis that loads; `None` for a file `document.load_one` loads with an error, which
/// `load` keeps and the callers skip.
fn covering(text: &str) -> Result<Option<Vec<String>>, Unjudged> {
    match topics_of(text) {
        Ok(topics) => Ok(Some(topics)),
        Err(unjudged) => match broken_reason(text) {
            Ok(Some(_)) => Ok(None),
            Ok(None) => Err(unjudged),
            Err(other) => Err(other),
        },
    }
}

/// The error `document.load_one` records for the file (`ClassName: first line of the message`), when this reader sees
/// it for certain: no frontmatter, YAML that libyaml refuses (its class and words), a frontmatter that is not a
/// mapping, a title, topics or dates that are not valid, or no `## Summary` as first section. `Ok(None)` for a file
/// that loads, `Err` for one this reader cannot judge (a YAML error it cannot word, a lone carriage return in the
/// frontmatter). A byte order mark opens the file as `frontmatter.split` takes it. A carriage return elsewhere changes nothing: Python splits the lines at `\n` and
/// takes the frontmatter's `\r\n` as `\n`.
pub(crate) fn broken_reason(text: &str) -> Result<Option<String>, Unjudged> {
    let Some(parts) = frontmatter::split(text) else {
        return Ok(Some("ValueError: no YAML frontmatter".to_owned()));
    };
    let head = yaml_text(&parts.head());
    let Ok(meta) = yaml::load(&head, Profile::Safe) else {
        let (class, line) = yaml::pyyaml_error(&head).ok_or(Unjudged)?;
        return Ok(Some(format!("{class}: {line}")));
    };
    if !matches!(meta, Value::Map(_)) {
        return Ok(Some("ValueError: frontmatter is not a mapping".to_owned()));
    }
    if !is_title(get(&meta, "title")) {
        return Ok(Some("ValueError: title is missing".to_owned()));
    }
    let topics_ok = matches!(get(&meta, "topics"),
        Some(Value::List(listed)) if listed.iter().all(|topic| matches!(topic, Value::Str(_))));
    if !topics_ok {
        return Ok(Some(
            "ValueError: topics must be a list of topic ids".to_owned(),
        ));
    }
    for key in ["created", "updated"] {
        if !is_date(get(&meta, key)) {
            return Ok(Some(format!("ValueError: {key} must be an ISO date")));
        }
    }
    let summary_first = starts_with_summary(text, parts.end());
    Ok((!summary_first).then(|| "ValueError: the first section must be `## Summary`".to_owned()))
}

/// The topics the frontmatter of a synthesis lists, whatever else is wrong with the file; `None` when they cannot be
/// read.
pub(super) fn declared_topics(text: &str) -> Option<Vec<String>> {
    let head = yaml_text(&frontmatter::split(text)?.head());
    let meta = yaml::load(&head, Profile::Safe).ok()?;
    let Some(Value::List(listed)) = get(&meta, "topics") else {
        return None;
    };
    listed
        .iter()
        .map(|topic| match topic {
            Value::Str(topic) => Some(topic.clone()),
            _ => None,
        })
        .collect()
}

/// Whether `document.load_one` certainly records an error for the text because its frontmatter is YAML that
/// `yaml.safe_load` refuses (whatever its words): a loader error on anything but a tag PyYAML builds a value from.
pub(crate) fn frontmatter_refused(text: &str) -> bool {
    frontmatter::split(text).is_some_and(|parts| {
        yaml::load(&yaml_text(&parts.head()), Profile::Safe)
            .is_err_and(|error| !error.is_tag_pyyaml_builds())
    })
}

/// `glob("*.md")`: the name ends with `.md` (in any case where the platform's file names ignore it).
pub(super) fn is_markdown(name: &str) -> bool {
    name.len()
        .checked_sub(3)
        .and_then(|at| name.get(at..))
        .is_some_and(|tail| files::is_named(tail, ".md"))
}

/// Whether the value is a text that is not blank.
fn is_title(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Str(title)) if !py::strip(title).is_empty())
}

/// `_meta_date`: a text or a day, not a time.
fn is_date(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Str(_) | Value::Date(_)))
}

/// The frontmatter as YAML reads its line ends: CRLF and a lone CR are line breaks (as in libyaml), on every OS.
fn yaml_text(head: &str) -> String {
    head.replace("\r\n", "\n").replace('\r', "\n")
}

pub(in crate::notes) fn topics_of(text: &str) -> Result<Vec<String>, Unjudged> {
    front_of(text).map(|(_, topics)| topics)
}

/// The title (`_meta_title`: stripped) and the topics of a synthesis that loads cleanly.
pub(super) fn front_of(text: &str) -> Result<(String, Vec<String>), Unjudged> {
    let parts = frontmatter::split(text).ok_or(Unjudged)?;
    let meta = yaml::load(&yaml_text(&parts.head()), Profile::Safe).map_err(|_| Unjudged)?;
    let Some(Value::List(listed)) = get(&meta, "topics") else {
        return Err(Unjudged);
    };
    let topics: Option<Vec<String>> = listed
        .iter()
        .map(|topic| match topic {
            Value::Str(id) => Some(id.clone()),
            _ => None,
        })
        .collect();
    let valid = matches!(meta, Value::Map(_))
        && is_title(get(&meta, "title"))
        && is_date(get(&meta, "created"))
        && is_date(get(&meta, "updated"));
    match topics {
        Some(topics) if valid && starts_with_summary(text, parts.end()) => {
            let Some(Value::Str(title)) = get(&meta, "title") else {
                return Err(Unjudged);
            };
            Ok((py::strip(title).to_owned(), topics))
        }
        _ => Err(Unjudged),
    }
}

/// `_meta_date(meta, "updated")` of a synthesis that loads: the text, or the day in ISO form.
pub(super) fn updated_of(text: &str) -> Option<String> {
    let parts = frontmatter::split(text)?;
    let meta = yaml::load(&yaml_text(&parts.head()), Profile::Safe).ok()?;
    match get(&meta, "updated")? {
        Value::Str(text) | Value::Date(text) => Some(text.clone()),
        _ => None,
    }
}

/// Whether the first `## ` heading after the frontmatter (outside code) is `Summary`. `Err` when that heading
/// is `Summary`.
fn starts_with_summary(text: &str, front_end: usize) -> bool {
    let skipped = text[..front_end].matches('\n').count();
    let lines: Vec<&str> = text.split('\n').collect();
    match headings(&lines, skipped).first() {
        Some((_, heading)) => handle_of(heading) == "summary",
        None => false,
    }
}

#[cfg(test)]
mod tests;
