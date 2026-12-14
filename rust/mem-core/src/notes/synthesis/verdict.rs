//! What `mem check` needs of the syntheses of a store (`notes/check.py` `rule_syntheses`, over
//! `syntheses.document.load`): the files that load cleanly, and whether a part or the summary has no problem.
//!
//! Only a file Python loads without error and this port reads as Python does is given back; any other (a parse
//! error Python words itself, a name or text that is not UTF-8, a carriage return, a heading with an accent) is
//! [`Stop::Unsupported`], and the command that asked goes to Python.

use super::covered::{broken_reason, front_of, is_markdown, updated_of};
use super::part::note_path;
use super::references;
use super::section::{self, SUMMARY};
use super::sources;
use crate::files;
use crate::notes::Stop;
use std::path::Path;

/// One section of a synthesis.
pub(in crate::notes) struct Part {
    pub(in crate::notes) handle: String,
    /// The heading as written.
    pub(in crate::notes) heading: String,
    /// 1-based line of its heading.
    pub(in crate::notes) line: usize,
    pub(in crate::notes) text: String,
}

/// A synthesis that loads without error.
pub(in crate::notes) struct Loaded {
    /// The file name without `.md`.
    pub(in crate::notes) handle: String,
    /// The path from the store, with `/`.
    pub(in crate::notes) rel: String,
    pub(in crate::notes) title: String,
    pub(in crate::notes) topics: Vec<String>,
    /// The `updated` field as Python prints it: the text, or the day in ISO form.
    pub(in crate::notes) updated: String,
    pub(in crate::notes) sections: Vec<Part>,
}

fn read_one(name: &str, path: &Path) -> Result<Loaded, Stop> {
    read_text(path).and_then(|text| parse_text(name, &text, false))
}

fn read_text(path: &Path) -> Result<String, Stop> {
    let bytes = std::fs::read(path).map_err(|_| Stop::Unsupported)?;
    String::from_utf8(bytes).map_err(|_| Stop::Unsupported)
}

/// The synthesis of a file that loads; `carriage_returns` lets the file hold them (see [`entries`]).
fn parse_text(name: &str, text: &str, carriage_returns: bool) -> Result<Loaded, Stop> {
    let (title, topics) = front_of(text).map_err(|_| Stop::Unsupported)?;
    let updated = updated_of(text).ok_or(Stop::Unsupported)?;
    let doc = if carriage_returns {
        section::parse_with_carriage_returns(text)
    } else {
        section::parse(text)
    }
    .map_err(|_| Stop::Unsupported)?;
    let sections = doc
        .sections
        .into_iter()
        .map(|found| Part {
            handle: found.handle,
            heading: found.title,
            line: found.heading + 1,
            text: found.text,
        })
        .collect();
    let handle = name[..name.len() - ".md".len()].to_owned();
    Ok(Loaded {
        rel: format!("syntheses/{name}"),
        handle,
        title,
        topics,
        updated,
        sections,
    })
}

/// `document.load_one(path_of(root / "syntheses", handle))` and the text it read: `None` for a handle with no file.
///
/// # Errors
/// [`Stop::Unsupported`] for a file that does not load cleanly or that this port reads differently.
pub(in crate::notes) fn load_one(
    root: &Path,
    handle: &str,
) -> Result<Option<(Loaded, String)>, Stop> {
    load_one_as(root, handle, false)
}

/// [`load_one`] for a file that may hold carriage returns, read as Python reads it (see [`entries`]): for a caller
/// that takes the handles and the sections' text as stored, and only through the units parser.
///
/// # Errors
/// [`Stop::Unsupported`] as for [`load_one`].
pub(in crate::notes) fn load_one_with_carriage_returns(
    root: &Path,
    handle: &str,
) -> Result<Option<(Loaded, String)>, Stop> {
    load_one_as(root, handle, true)
}

fn load_one_as(
    root: &Path,
    handle: &str,
    carriage_returns: bool,
) -> Result<Option<(Loaded, String)>, Stop> {
    let name = format!("{handle}.md");
    let path = root.join("syntheses").join(&name);
    if !files::is_file(&path) {
        return Ok(None);
    }
    let text = read_text(&path)?;
    Ok(Some((parse_text(&name, &text, carriage_returns)?, text)))
}

/// `document.load(root / "syntheses")`: the syntheses sorted by handle; none for a folder that is not there.
///
/// # Errors
/// [`Stop::Unsupported`] for a file that does not load cleanly or that this port reads differently.
pub(in crate::notes) fn load(root: &Path) -> Result<Vec<Loaded>, Stop> {
    let folder = root.join("syntheses");
    if !files::is_dir(&folder) {
        return Ok(Vec::new());
    }
    let mut loaded = Vec::new();
    for entry in std::fs::read_dir(&folder).map_err(|_| Stop::Unsupported)? {
        let entry = entry.map_err(|_| Stop::Unsupported)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or(Stop::Unsupported)?;
        if is_markdown(name) && files::is_file(&entry.path()) {
            loaded.push(read_one(name, &entry.path())?);
        }
    }
    loaded.sort_by(|a, b| a.handle.cmp(&b.handle));
    Ok(loaded)
}

/// What `document.load` gives for one file of the folder: the synthesis, or the error it records for a file that
/// does not load (`ClassName: message`).
pub(in crate::notes) enum Entry {
    Loaded(Loaded),
    /// The path from the store (with `/`), the file's path as pathlib prints it, and the error.
    Broken {
        rel: String,
        path: String,
        error: String,
    },
}

/// `document.load(root / "syntheses")` for a caller that skips the files with an error or says so (`mem synthesis
/// list`): the entries sorted by handle, a file with carriage returns read as Python reads it. The sections' text is
/// as stored, so a caller must not judge it.
///
/// # Errors
/// [`Stop::Unsupported`] for a file this port cannot judge the way Python loads it (a YAML error it cannot word, a
/// byte order mark, a name or text that is not UTF-8) or a path pathlib prints in a form this port does not word.
pub(in crate::notes) fn entries(root: &Path) -> Result<Vec<Entry>, Stop> {
    let folder = root.join("syntheses");
    if !files::is_dir(&folder) {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&folder).map_err(|_| Stop::Unsupported)? {
        let entry = entry.map_err(|_| Stop::Unsupported)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or(Stop::Unsupported)?;
        if is_markdown(name) && files::is_file(&entry.path()) {
            let text = read_text(&entry.path())?;
            let handle = name[..name.len() - ".md".len()].to_owned();
            let loaded = match broken_reason(&text).map_err(|_| Stop::Unsupported)? {
                Some(error) => {
                    let path = files::path_text(&entry.path()).ok_or(Stop::Unsupported)?;
                    Entry::Broken {
                        rel: format!("syntheses/{name}"),
                        path,
                        error,
                    }
                }
                None => Entry::Loaded(parse_text(name, &text, true)?),
            };
            found.push((handle, loaded));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found.into_iter().map(|(_, entry)| entry).collect())
}

/// Some synthesis of the store certainly has an error for `document.load` (`broken_reason`): the store holds only
/// files this port reads as UTF-8, and at least one is no valid synthesis. `false` also when it cannot say.
pub(in crate::notes) fn has_invalid(root: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(root.join("syntheses")) else {
        return false;
    };
    let mut broken = false;
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let path = entry.path();
        let named = entry.file_name().to_str().is_some_and(is_markdown);
        if !named || !files::is_file(&path) {
            continue;
        }
        let Ok(text) = read_text(&path) else {
            return false;
        };
        broken |= matches!(broken_reason(&text), Ok(Some(_)));
    }
    broken
}

/// Whether text with no code, no carriage return and only ASCII is one this port judges as Python does.
pub(super) fn judged(text: &str) -> bool {
    text.is_ascii() && !text.contains(['`', '\r']) && !text.contains("~~~")
}

/// `document.summary_problems` finds none: the summary holds no reference. `false` also for a text not judged.
#[must_use]
pub(in crate::notes) fn summary_is_clean(text: &str) -> bool {
    if !judged(text) {
        return false;
    }
    let found = references::parse(text);
    found.targets.is_empty() && !found.unjudged
}

/// `document.validate_section` finds none for the part. `false` also for a text not judged.
#[must_use]
pub(in crate::notes) fn part_is_clean(root: &Path, text: &str) -> bool {
    sources::accepts(text, &|target| note_path(root, target))
}

/// Whether the section is the summary.
#[must_use]
pub(in crate::notes) fn is_summary(handle: &str) -> bool {
    handle == SUMMARY
}

#[cfg(test)]
mod tests;
