//! The pure part of `mem synthesis new` (`commands/synthesis.py` `_synthesis_new_topics`, `_synthesis_create`;
//! `syntheses/edit.py` `render_new`, `create`): from the options, the known topics and the topics the other
//! syntheses cover to the file's path and text.
//!
//! Every refusal of Python (no topic, an unknown topic, a topic another synthesis covers, a slug that is not a
//! handle) is `Err` with Python's message; an input this port cannot vouch for is `Err` with the reason, and the
//! command hands the call over before it writes.

use super::super::topics::Topics;
use super::covered::Covering;
use crate::py;
use crate::yaml::{Layout, Value, dump};

/// `memory_cli/templates/synthesis.md`; a test compares it with the file.
pub(super) const TEMPLATE: &str = "---\n{frontmatter}---\n\n## Summary\n\n{summary}\n";
const FRONTMATTER_SLOT: &str = "{frontmatter}";
const SUMMARY_SLOT: &str = "{summary}";

pub(in crate::notes) type Refused = &'static str;

/// What the command writes: the file's path below the store and its whole text.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub rel: String,
    pub slug: String,
    pub text: String,
}

/// The options of `mem synthesis new`; the summary is the text read from `--summary-file`, empty without it.
pub(super) struct Options<'a> {
    pub title: &'a str,
    pub slug: &'a str,
    pub summary: &'a str,
    pub today: &'a str,
}

/// `document._HANDLE`: `[a-z0-9]+(-[a-z0-9]+)*`.
pub(in crate::notes) fn is_handle(slug: &str) -> bool {
    slug.split('-').all(|word| {
        !word.is_empty()
            && word
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

/// `_synthesis_new_topics`: the listed topics, each known and none covered by another synthesis (`covered`, by
/// handle). `Err` is Python's message.
pub(super) fn checked_topics<'a>(
    option: &'a str,
    known: &Topics,
    covered: &[Covering],
) -> Result<Vec<&'a str>, String> {
    let listed: Vec<&str> = option
        .split(',')
        .map(py::strip)
        .filter(|topic| !topic.is_empty())
        .collect();
    if listed.is_empty() {
        return Err("at least one topic is required".to_owned());
    }
    if let Some(topic) = listed.iter().find(|topic| !known.contains(topic)) {
        return Err(format!(
            "unknown topic '{topic}': use an id from topics.yaml or add it there"
        ));
    }
    for other in covered {
        if let Some(topic) = listed.iter().find(|t| other.topics.iter().any(|o| o == *t)) {
            return Err(format!(
                "s:{} already covers the topic {topic}; add a part to it.",
                other.handle
            ));
        }
    }
    Ok(listed)
}

/// `render_new`: the template with the frontmatter of `title` and `topics` and the summary filled in.
pub(in crate::notes) fn render(
    (title, topics): (&str, &[&str]),
    summary: &str,
    today: &str,
) -> Result<String, Refused> {
    let meta = Value::Map(vec![
        (text("title"), text(title)),
        (
            text("topics"),
            Value::List(topics.iter().map(|topic| text(topic)).collect()),
        ),
        (text("created"), text(today)),
        (text("updated"), text(today)),
    ]);
    let head = dump(&meta, Layout::LeafFlow).map_err(|_| "a value the emitter refuses")?;
    // The same two replacements in the same order: a title that holds the summary slot receives it, as in Python.
    Ok(TEMPLATE
        .replace(FRONTMATTER_SLOT, &head)
        .replace(SUMMARY_SLOT, summary.trim_matches('\n')))
}

/// Why a synthesis has no plan.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// Python refuses it, with this message (`create`).
    Refused(String),
    /// Something this port does not write as Python does.
    Unjudged(&'static str),
}

/// The plan of a synthesis: its file and text, for topics already checked by [`checked_topics`].
pub(super) fn plan(options: &Options, listed: &[&str]) -> Result<Plan, Stop> {
    let Options {
        title,
        slug,
        summary,
        today,
        ..
    } = *options;
    if !is_handle(slug) {
        return Err(Stop::Refused(format!(
            "invalid slug {}: use lowercase letters, digits and hyphens",
            py::repr::repr(slug)
        )));
    }
    // a line break or other control character in a title or topic would not read back as written
    if title.chars().any(char::is_control) || listed.iter().any(|t| t.chars().any(char::is_control))
    {
        return Err(Stop::Unjudged(
            "a control character in the title or a topic: remove it",
        ));
    }
    let rendered = render((title, listed), summary, today)
        .map_err(|_| Stop::Unjudged("a value the emitter refuses"))?;
    Ok(Plan {
        rel: format!("syntheses/{slug}.md"),
        slug: slug.to_owned(),
        text: rendered,
    })
}

#[cfg(test)]
mod tests;
