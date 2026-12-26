//! Which notes are literature and which file holds a note's source text.

use super::Unreadable;
use crate::files;
use crate::notes::discover::{note_files, stat_raises};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The folder below the store that holds each literature note's fetched sources.
const SOURCES_DIR: &str = ".sources";

/// A source text file: its name in `.sources/<note-stem>/` and its path.
#[derive(Debug, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub path: PathBuf,
}

/// The `rel` of every literature note (`discover_notes` filtered on its type; a note that fails to parse still is one).
///
/// # Errors
/// [`Unreadable`] where Python's `is_file` on a note candidate raises.
pub fn literature_rels(root: &Path) -> Result<HashSet<String>, Unreadable> {
    if stat_raises(root) {
        return Err(Unreadable);
    }
    Ok(note_files(root)
        .into_iter()
        .filter(|(kind, ..)| *kind == "literature")
        .map(|(.., rel)| rel)
        .collect())
}

/// The largest `.txt` (ties by name) of `.sources/<stem>/`, else its largest `.md`; links are not sources.
///
/// # Errors
/// [`Unreadable`] where Python's `is_dir`, `is_file` or `stat` on the folder or a candidate raises.
pub fn source_text(root: &Path, stem: &str) -> Result<Option<Source>, Unreadable> {
    let folder = root.join(SOURCES_DIR).join(stem);
    if files::stat_raises(&folder) {
        return Err(Unreadable);
    }
    if !files::is_dir(&folder) {
        return Ok(None);
    }
    for suffix in [".txt", ".md"] {
        let mut found = Vec::new();
        for (name, path) in files::glob_suffix(&folder, suffix).map_err(|_| Unreadable)? {
            if files::stat_raises(&path) {
                return Err(Unreadable);
            }
            if files::is_file(&path) && !files::is_link(&path) {
                let size = std::fs::metadata(&path).map_err(|_| Unreadable)?.len();
                found.push((size, name, path));
            }
        }
        let best = found.into_iter().min_by(|a, b| {
            Reverse(a.0)
                .cmp(&Reverse(b.0))
                .then_with(|| files::code_points(&a.1).cmp(files::code_points(&b.1)))
        });
        if let Some((_, name, path)) = best {
            return Ok(Some(Source { name, path }));
        }
    }
    Ok(None)
}
