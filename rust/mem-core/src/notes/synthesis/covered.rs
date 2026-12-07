//! The topics the syntheses of a store cover (`syntheses.document.load` and `load_one`, as far as a new synthesis
//! needs them): a file that loads cleanly gives its topics; a file Python would load with an error, which it skips,
//! or one this reader cannot judge the same way is [`Unjudged`], and the command goes to Python.

use super::super::meta::get;
use crate::files;
use crate::frontmatter;
use crate::py;
use crate::yaml::{self, Profile, Value};
use std::path::Path;

/// A synthesis file this port does not read as Python does.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Unjudged;

/// The topics of each synthesis in `folder` (a folder that is not there has none).
pub(super) fn covered_by(folder: &Path) -> Result<Vec<Vec<String>>, Unjudged> {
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
            found.push(topics_of(&text)?);
        }
    }
    Ok(found)
}

/// `glob("*.md")`: the name ends with `.md` (in any case where the platform's file names ignore it).
fn is_markdown(name: &str) -> bool {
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

fn topics_of(text: &str) -> Result<Vec<String>, Unjudged> {
    let parts = frontmatter::split(text).ok_or(Unjudged)?;
    let meta = yaml::load(&parts.head(), Profile::Safe).map_err(|_| Unjudged)?;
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
        Some(topics) if valid && starts_with_summary(text, parts.end())? => Ok(topics),
        _ => Err(Unjudged),
    }
}

/// `document._H2` on a line: the heading of a `## ` line.
fn heading_of(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("##")?;
    let heading = rest.strip_prefix(' ')?.trim_start_matches(' ');
    let starts_text = heading.chars().next().is_some_and(|c| !py::is_space(c));
    starts_text.then(|| py::strip(heading))
}

/// The marker of a fence line: three or more backticks or tildes after at most three spaces.
fn fence_marker(line: &str) -> Option<char> {
    let rest = line.trim_start_matches(' ');
    let marker = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    (line.len() - rest.len() <= 3 && rest.starts_with(&marker.to_string().repeat(3)))
        .then_some(marker)
}

/// `section_handle`, for a heading that is ASCII: lower case, runs of other characters as one hyphen.
fn handle_of(heading: &str) -> String {
    let mut handle = String::new();
    for c in heading.to_ascii_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            handle.push(c);
        } else if !handle.ends_with('-') {
            handle.push('-');
        }
    }
    handle.trim_matches('-').to_owned()
}

/// Whether the first `## ` heading after the frontmatter (outside code) is `Summary`. `Err` when that heading
/// is not ASCII: Python folds its accents, which this port does not.
fn starts_with_summary(text: &str, front_end: usize) -> Result<bool, Unjudged> {
    let skipped = text[..front_end].matches('\n').count();
    let mut fence: Option<char> = None;
    for line in text.split('\n').skip(skipped) {
        let line = line.trim_end_matches('\r');
        if let Some(marker) = fence_marker(line) {
            fence = if fence == Some(marker) {
                None
            } else {
                fence.or(Some(marker))
            };
        } else if fence.is_none()
            && let Some(heading) = heading_of(line)
        {
            return if heading.is_ascii() {
                Ok(handle_of(heading) == "summary")
            } else {
                Err(Unjudged)
            };
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
