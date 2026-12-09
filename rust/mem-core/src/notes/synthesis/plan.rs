//! The pure part of `mem synthesis new` (`commands/synthesis.py` `_synthesis_new_topics`, `_synthesis_create`;
//! `syntheses/edit.py` `render_new`, `create`): from the options, the known topics and the topics the other
//! syntheses cover to the file's path and text.
//!
//! The plan answers only what Python accepts. Every refusal of Python (no topic, an unknown topic, a topic another
//! synthesis covers, a slug that is not a handle) and every input this port cannot vouch for is `Err` with the
//! reason, and the command hands the call over before it writes.

use super::super::topics::Topics;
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
    pub topics: &'a str,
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

/// The listed topics, each known and none covered by another synthesis (`covered` holds the topics of each).
fn checked_topics<'a>(
    option: &'a str,
    known: &Topics,
    covered: &[Vec<String>],
) -> Result<Vec<&'a str>, Refused> {
    let listed: Vec<&str> = option
        .split(',')
        .map(py::strip)
        .filter(|topic| !topic.is_empty())
        .collect();
    if listed.is_empty() {
        return Err("no topic");
    }
    if listed.iter().any(|topic| !known.contains(topic)) {
        return Err("an unknown topic");
    }
    let clash = covered
        .iter()
        .any(|other| listed.iter().any(|topic| other.iter().any(|t| t == topic)));
    if clash {
        return Err("a topic another synthesis covers");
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

/// The plan of a synthesis: its file and text.
pub(super) fn plan(
    options: &Options,
    known: &Topics,
    covered: &[Vec<String>],
) -> Result<Plan, Refused> {
    let Options {
        title,
        topics,
        slug,
        summary,
        today,
    } = *options;
    if [title, topics, slug]
        .iter()
        .any(|value| value.chars().any(char::is_control))
    {
        return Err("a control character in a text");
    }
    let listed = checked_topics(topics, known, covered)?;
    if !is_handle(slug) {
        return Err("a slug that is not a handle");
    }
    let rendered = render((title, &listed), summary, today)?;
    Ok(Plan {
        rel: format!("syntheses/{slug}.md"),
        slug: slug.to_owned(),
        text: rendered,
    })
}

#[cfg(test)]
mod tests;
