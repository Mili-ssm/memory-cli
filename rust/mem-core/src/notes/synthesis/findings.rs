//! What `mem check` says about one section of a loaded synthesis (`notes/check.py` `_section_messages`): the
//! problems of a part (`sources::problems`) or of the summary (`document.summary_problems`), then the references and
//! sources that name a superseded note.
//!
//! A section this port cannot judge as Python does (a link whose escapes are read twice) is [`Stop::Message`].

use super::reference::target_of;
use super::references;
use super::sources::{self, is_relative, links};
use super::verdict::Part;
use crate::notes::Stop;
use crate::py::quote::unquote;
use std::path::{Path, PathBuf};

/// A note that names a successor: the file it resolves to and the handle it names.
pub(in crate::notes) type Superseded = (PathBuf, String);

/// The file part of a target for `_resolved`, which unquotes it a second time: `None` where that changes it.
fn file_of(target: &str) -> Option<String> {
    let file = references::file_part(target)?;
    (unquote(&file) == file).then_some(file)
}

/// `document.summary_problems`: each reference of the summary, those with no sentence before them too.
fn summary_messages(text: &str) -> Vec<String> {
    let mut found = references::parse(text).refs;
    found.sort_by_key(|reference| reference.start);
    found
        .iter()
        .map(|reference| {
            let file = references::unquoted_file(reference.target(text));
            format!(
                "reference {file} stands in the Summary, which is not a part: a reference stands after the sentence it supports, in a part"
            )
        })
        .collect()
}

/// The last non-blank line of a part when it opens with `Sources:` (`_sources_line`).
fn sources_line(text: &str) -> Option<&str> {
    text.split('\n')
        .rev()
        .find(|line| !line.trim().is_empty())
        .filter(|line| line.starts_with("Sources:"))
}

/// The `superseded` lines of `_section_messages`: each reference (once), then each source, that resolves to a note
/// that names a successor.
fn superseded_messages(
    root: &Path,
    text: &str,
    superseded: &[Superseded],
) -> Result<Vec<String>, Stop> {
    if superseded.is_empty() {
        return Ok(Vec::new());
    }
    let named = |target: &str| -> Result<Option<&str>, Stop> {
        let file = file_of(target).ok_or_else(unread)?;
        let path = target_of(root, &file).ok_or_else(unread)?.path;
        Ok(superseded
            .iter()
            .find(|(note, _)| *note == path)
            .map(|(_, successor)| successor.as_str()))
    };
    let found = references::parse(text);
    if found.undecodable {
        return Err(unread());
    }
    let mut cited: Vec<(&str, String)> = Vec::new();
    for target in &found.targets {
        let file = references::file_part(target).ok_or_else(unread)?;
        if !cited.iter().any(|(_, seen)| *seen == file) {
            cited.push(("reference", file));
        }
    }
    let line = sources_line(text).unwrap_or("");
    for (_, target) in links(line) {
        if is_relative(target) {
            let file = references::file_part(target).ok_or_else(unread)?;
            cited.push(("source", file));
        }
    }
    let mut out = Vec::new();
    for (kind, target) in cited {
        if let Some(successor) = named(&target)? {
            out.push(format!(
                "{kind} {target} is superseded by {successor}: point to it"
            ));
        }
    }
    Ok(out)
}

/// The messages of a section, each to be worded `section "<heading>": <message>`.
///
/// # Errors
/// [`Stop::Message`] for a section with a link that cannot be read.
pub(in crate::notes) fn section_messages(
    root: &Path,
    section: &Part,
    superseded: &[Superseded],
) -> Result<Vec<String>, Stop> {
    if super::verdict::is_summary(&section.handle) {
        return Ok(summary_messages(&section.text));
    }
    let mut out = sources::problems(&section.text, &|target| target_of(root, target))
        .map_err(|_| unread())?;
    out.extend(superseded_messages(root, &section.text, superseded)?);
    Ok(out)
}

#[cfg(test)]
mod tests;

fn unread() -> Stop {
    Stop::Message("a link in a synthesis section cannot be read: fix its escapes".to_owned())
}
