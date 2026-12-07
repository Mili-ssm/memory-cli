//! The rules that walk the store's files: 12 (requirements: left to Python), 13 (file size) and 17 (merge
//! leftovers) of `notes/check.py`.

use super::{Context, Problem};
use crate::files;
use crate::memories::{GLOBAL_DIR, Scope, load_memories};
use crate::notes::Stop;
use crate::py::universal_newlines;
use std::path::{Path, PathBuf};

const REQUIREMENTS: &str = "docs/requirements.md";
const PROJECTS_DIR: &str = "projects";
/// The size above which a file is never staged (`store_limits.MAX_FILE_BYTES`).
const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// Folder names `.gitignore` keeps out of git (`store_limits.UNTRACKED_DIRS`).
const UNTRACKED_DIRS: [&str; 4] = ["__pycache__", ".venv", "target", "node_modules"];

/// Rule 12 reads `docs/requirements.md` when it exists; its rows are checked by Python.
///
/// # Errors
/// [`Stop::Unsupported`] when the file exists.
pub(super) fn requirements_file(root: &Path) -> Result<(), Stop> {
    if files::is_file(&root.join(REQUIREMENTS)) {
        Err(Stop::Unsupported)
    } else {
        Ok(())
    }
}

/// The visible files git could track: hidden names, ignored folders and `research/<id>/data/` are skipped
/// (`_walked_files`). A folder link is not entered.
fn walk(dir: &Path, parts: &mut Vec<String>, found: &mut Vec<PathBuf>) -> Result<(), Stop> {
    let entries = std::fs::read_dir(dir).map_err(|_| Stop::Unsupported)?;
    let inside_research = parts.len() == 2 && parts[0] == "research";
    let mut folders = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| Stop::Unsupported)?;
        let name = files::name_text(&entry.file_name()).ok_or(Stop::Unsupported)?;
        let path = entry.path();
        if files::is_dir(&path) {
            let local_data = inside_research && name == "data";
            if !name.starts_with('.') && !UNTRACKED_DIRS.contains(&name.as_str()) && !local_data {
                folders.push((name, path));
            }
        } else if !name.starts_with('.') {
            found.push(path);
        }
    }
    for (name, path) in folders {
        if !files::is_link(&path) {
            parts.push(name);
            walk(&path, parts, found)?;
            parts.pop();
        }
    }
    Ok(())
}

fn walked_files(root: &Path) -> Result<Vec<PathBuf>, Stop> {
    let mut found = Vec::new();
    walk(root, &mut Vec::new(), &mut found)?;
    Ok(found)
}

fn rel_of(root: &Path, path: &Path) -> Result<String, Stop> {
    path.strip_prefix(root)
        .ok()
        .and_then(|p| {
            p.components()
                .map(|c| c.as_os_str().to_str())
                .collect::<Option<Vec<_>>>()
        })
        .map(|parts| parts.join("/"))
        .ok_or(Stop::Unsupported)
}

fn size_of(path: &Path) -> Option<u64> {
    std::fs::symlink_metadata(path).ok().map(|m| m.len())
}

/// Rule 13: no file over 5 MB (sizes only; contents are never read). A broken or vanished file is no finding.
pub(super) fn file_size(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    for path in walked_files(context.root)? {
        if size_of(&path).is_some_and(|size| size > MAX_FILE_BYTES) {
            out.push(Problem::new(
                rel_of(context.root, &path)?,
                1,
                "file over 5 MB: keep it out of git and link it by https:// URL (spec 5.1)",
            ));
        }
    }
    Ok(())
}

/// A line starting with `<<<<<<< ` and a later line starting with `>>>>>>> ` (`has_markers`).
fn has_markers(text: &str) -> bool {
    let text = universal_newlines(text);
    let mut rest = text.split('\n');
    rest.any(|line| line.starts_with("<<<<<<< ")) && rest.any(|line| line.starts_with(">>>>>>> "))
}

/// The files under the size cap that decode as UTF-8 and hold conflict markers (same walk as rule 13).
fn marked_files(root: &Path) -> Result<Vec<String>, Stop> {
    let mut found = Vec::new();
    for path in walked_files(root)? {
        if size_of(&path).is_none_or(|size| size > MAX_FILE_BYTES) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if String::from_utf8(bytes).is_ok_and(|text| has_markers(&text)) {
            found.push(rel_of(root, &path)?);
        }
    }
    found.sort();
    Ok(found)
}

/// Rule 17: no conflict markers in a text file, and every memory file (`memories/` and `projects/*/`) parses. A
/// marked memory is reported once, as marked.
pub(super) fn merge_leftovers(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    let root = context.root;
    let marked = marked_files(root)?;
    out.extend(
        marked
            .iter()
            .map(|rel| Problem::new(rel, 1, "conflict markers left in the file")),
    );
    let mut memories = load_memories(&root.join(GLOBAL_DIR), Scope::Global);
    if let Ok(entries) = std::fs::read_dir(root.join(PROJECTS_DIR)) {
        for entry in entries.filter_map(Result::ok) {
            memories.extend(load_memories(&entry.path(), Scope::Project));
        }
    }
    for memory in memories {
        let (Some(error), Some(path)) = (&memory.error, &memory.path) else {
            continue;
        };
        let rel = rel_of(root, path)?;
        if marked.contains(&rel) {
            continue;
        }
        // PyYAML words its own errors; the port's YAML errors carry another text.
        if error.starts_with("YAMLError") {
            return Err(Stop::Unsupported);
        }
        out.push(Problem::new(
            rel,
            1,
            format!("memory does not parse: {error}"),
        ));
    }
    Ok(())
}
