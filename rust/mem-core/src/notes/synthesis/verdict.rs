//! What `mem check` needs of the syntheses of a store (`notes/check.py` `rule_syntheses`, over
//! `syntheses.document.load`): the files that load cleanly, and whether a part or the summary has no problem.
//!
//! Only a file Python loads without error and this port reads as Python does is given back; any other (a parse
//! error Python words itself, a name or text that is not UTF-8) is
//! A file that does not load is [`Stop::Message`].

use super::covered::{broken_reason, front_of, is_markdown, updated_of};
use super::section::{self, SUMMARY};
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

fn read_text(path: &Path) -> Result<String, Stop> {
    let unread = |why: &str| Stop::Message(format!("{} {why}", path.display()));
    let bytes = std::fs::read(path).map_err(|error| unread(&format!("cannot be read: {error}")))?;
    String::from_utf8(bytes).map_err(|_| unread("is not valid UTF-8"))
}

/// The synthesis of a file that loads.
fn parse_text(name: &str, text: &str) -> Result<Loaded, Stop> {
    let broken = || {
        Stop::Message(format!(
            "syntheses/{name} does not load as a synthesis: run mem check"
        ))
    };
    let (title, topics) = front_of(text).map_err(|_| broken())?;
    let updated = updated_of(text).ok_or_else(broken)?;
    let doc = section::parse(text).map_err(|_| broken())?;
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
/// [`Stop::Message`] naming a file that does not load.
pub(in crate::notes) fn load_one(
    root: &Path,
    handle: &str,
) -> Result<Option<(Loaded, String)>, Stop> {
    let name = format!("{handle}.md");
    let path = root.join("syntheses").join(&name);
    if !files::is_file(&path) {
        return Ok(None);
    }
    let text = read_text(&path)?;
    Ok(Some((parse_text(&name, &text)?, text)))
}

/// `document.load(root / "syntheses")`: the syntheses that load, sorted by handle; none for a folder that is not
/// there.
///
/// # Errors
/// None at present.
pub(in crate::notes) fn load(root: &Path) -> Result<Vec<Loaded>, Stop> {
    Ok(entries(root)?
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Loaded(found) => Some(found),
            Entry::Broken { .. } => None,
        })
        .collect())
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
/// list`): the entries sorted by handle. The sections' text is
/// as stored, so a caller must not judge it.
///
/// # Errors
/// None at present.
#[expect(clippy::unnecessary_wraps, reason = "one signature with `load_one`")]
pub(in crate::notes) fn entries(root: &Path) -> Result<Vec<Entry>, Stop> {
    let folder = root.join("syntheses");
    // Python lists nothing for a folder it cannot read
    let Ok(listing) = std::fs::read_dir(&folder) else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for entry in listing.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !is_markdown(&name) || !files::is_file(&entry.path()) {
            continue;
        }
        let handle = name[..name.len() - ".md".len()].to_owned();
        let broken = |error: String| Entry::Broken {
            rel: format!("syntheses/{name}"),
            path: entry.path().display().to_string(),
            error,
        };
        let loaded = match std::fs::read(entry.path()).map(String::from_utf8) {
            Err(error) => broken(format!("OSError: {error}")),
            Ok(Err(_)) => broken("UnicodeDecodeError: the file is not valid UTF-8".to_owned()),
            Ok(Ok(text)) => match broken_reason(&text) {
                Ok(None) => parse_text(&name, &text).map_or_else(
                    |_| broken("ValueError: the file does not load".to_owned()),
                    Entry::Loaded,
                ),
                Ok(Some(error)) => broken(error),
                Err(_) => broken("YAMLError: the frontmatter is not valid YAML".to_owned()),
            },
        };
        found.push((handle, loaded));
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

/// Whether the section is the summary.
#[must_use]
pub(in crate::notes) fn is_summary(handle: &str) -> bool {
    handle == SUMMARY
}

#[cfg(test)]
mod tests;
