//! Naming a note: `commands.common.resolve_note`. An argument is a path, a handle or a unique prefix of one.

use super::discover::note_files;
use crate::files;
use std::path::{Path, PathBuf};

/// What an argument names inside the notes root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// The file, as a resolved absolute path, and its path below the resolved root.
    One(PathBuf, String),
    /// Several notes match: their root-relative paths, sorted.
    Many(Vec<String>),
    None,
}

/// A note's handle: the file stem of a literature or knowledge note, the folder id of an investigation.
pub(super) fn handle(rel: &str) -> &str {
    let path = Path::new(rel);
    let part = if rel.starts_with("research/") {
        path.parent().and_then(Path::file_name)
    } else {
        path.file_stem()
    };
    part.and_then(|p| p.to_str()).unwrap_or("")
}

/// Notes an ambiguity refusal lists.
const AMBIGUOUS_LISTED: usize = 10;

/// What `common.resolve_note` prints to stderr for an argument that names several notes: the first ten, one per line.
#[must_use]
pub fn ambiguous_text(arg: &str, found: &[String]) -> String {
    let listed: String = found
        .iter()
        .take(AMBIGUOUS_LISTED)
        .flat_map(|rel| [rel.as_str(), "\n"])
        .collect();
    format!("ambiguous: {arg} matches {} notes:\n{listed}", found.len())
}

fn sorted(mut rels: Vec<String>) -> Vec<String> {
    rels.sort_by(|a, b| files::code_points(a).cmp(files::code_points(b)));
    rels
}

fn posix(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// The `.md` file `arg` names inside `root`: a path (root-relative or absolute) first, else a handle (with or
/// without `.md`), else, when `prefix` and `arg` does not end in `.md`, a unique prefix of a handle or of a
/// root-relative path. An exact handle or path wins over prefixes. No note is parsed.
#[must_use]
pub fn resolve_note(root: &Path, arg: &str, prefix: bool) -> Resolved {
    let Ok(root) = files::real_path(root) else {
        return Resolved::None;
    };
    let asked = Path::new(arg);
    let joined = if asked.is_absolute() {
        asked.to_owned()
    } else {
        root.join(asked)
    };
    // `Path.resolve()` of a file that exists; one that does not cannot satisfy `is_file` below.
    if let Ok(path) = files::real_path(&joined)
        && path.extension().is_some_and(|e| e == "md")
        && files::is_file(&path)
        && let Ok(rel) = path.strip_prefix(&root)
    {
        let rel = posix(rel);
        return Resolved::One(path, rel);
    }
    let name = arg.strip_suffix(".md").unwrap_or(arg);
    if name.is_empty() {
        return Resolved::None;
    }
    let rels = sorted(
        note_files(&root)
            .into_iter()
            .map(|(_, _, rel)| rel)
            .collect(),
    );
    let exact: Vec<String> = rels
        .iter()
        .filter(|r| handle(r) == name || r.strip_suffix(".md").unwrap_or(r) == name)
        .cloned()
        .collect();
    let found = if exact.is_empty() && prefix && name == arg {
        rels.iter()
            .filter(|r| handle(r).starts_with(name) || r.starts_with(name))
            .cloned()
            .collect()
    } else {
        exact
    };
    match found.len() {
        0 => Resolved::None,
        1 => Resolved::One(root.join(&found[0]), found[0].clone()),
        _ => Resolved::Many(found),
    }
}

#[cfg(test)]
mod tests;
