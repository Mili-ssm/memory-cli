//! The `.memory/` line of `.git/info/exclude` (`locations.py::ensure_excluded`), which `mem remember` and
//! `mem projects unlink` add before they make a project's own `.memory/`: planned up to the write, then written.

use super::Outcome;
use super::refuse;
use crate::memories::{PROJECT_DIR, locations};
use crate::py::{strip, universal_newlines};
use std::path::{Path, PathBuf};

const EXCLUDE_LINES: [&str; 4] = [".memory/", ".memory", "/.memory/", "/.memory"];

/// What the call does to `.git/info/exclude`.
pub(in crate::memories) enum Exclude {
    Nothing,
    /// The read failed.
    Failed,
    Write(PathBuf, String),
}

/// `ensure_excluded(project)` up to the write. `Err` is the refusal of a file that is not UTF-8.
pub(in crate::memories) fn plan(project: &Path) -> Result<Exclude, Outcome> {
    if project.join(PROJECT_DIR).exists() {
        return Ok(Exclude::Nothing);
    }
    let Some(common) = locations::common_dir(project) else {
        return Ok(Exclude::Nothing);
    };
    let exclude = common.join("info").join("exclude");
    let existing = if exclude.exists() {
        match std::fs::read(&exclude) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => universal_newlines(&text),
                Err(_) => {
                    return Err(refuse(&format!(
                        "{} is not UTF-8; nothing was written.",
                        exclude.display()
                    )));
                }
            },
            Err(_) => return Ok(Exclude::Failed),
        }
    } else {
        String::new()
    };
    if existing
        .lines()
        .any(|line| EXCLUDE_LINES.contains(&strip(line)))
    {
        return Ok(Exclude::Nothing);
    }
    let separator = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    Ok(Exclude::Write(
        exclude,
        format!("{existing}{separator}{PROJECT_DIR}/\n"),
    ))
}

/// Writes what [`plan`] built; `false` when the folder or the file cannot be made.
pub(in crate::memories) fn write(path: &Path, text: &str) -> bool {
    let made = path
        .parent()
        .is_some_and(|folder| std::fs::create_dir_all(folder).is_ok());
    made && std::fs::write(path, text).is_ok()
}
