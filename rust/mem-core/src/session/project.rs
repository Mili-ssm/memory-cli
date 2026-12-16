//! The project lines of the session start text: files left in a linked project's own `.memory/`
//! (`project_move.leftovers`) and the parents and children (`memories/relatives.py`).

use super::Unsupported;
use crate::files::{is_dir, is_link};
use crate::memories::search::{Folders, parent_labels};
use std::path::Path;

const TEMP_SUFFIX: &str = ".mem-move.tmp";
const CHILDREN_LISTED: usize = 5;

/// `children.memories_label`.
pub(super) fn memories_label(count: usize) -> String {
    if count == 1 {
        "1 memory".to_owned()
    } else {
        format!("{count} memories")
    }
}

/// `children.live_file_count`: the top-level `*.md` entries that are not dot files, by name.
fn live_file_count(folder: &Path) -> usize {
    // An error anywhere in the scan counts nothing, as `except OSError: return 0` does around the whole sum
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    let mut count = 0;
    for entry in entries {
        let Ok(entry) = entry else {
            return 0;
        };
        let name = entry.file_name();
        let bytes = name.as_encoded_bytes();
        if bytes.ends_with(b".md") && !bytes.starts_with(b".") {
            count += 1;
        }
    }
    count
}

/// `project_move.leftovers`: the regular files under `local`, links and temporary files not counted.
fn leftovers(local: &Path) -> Result<usize, Unsupported> {
    if !is_dir(local) {
        return Ok(0);
    }
    let mut count = 0;
    let mut stack = vec![local.to_owned()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(path);
            } else if is_link(&path) {
                if is_dir(&path) {
                    return Err(Unsupported::new("a symlinked folder in .memory/"));
                }
            } else if kind.is_file()
                && !entry
                    .file_name()
                    .as_encoded_bytes()
                    .ends_with(TEMP_SUFFIX.as_bytes())
            {
                count += 1;
            }
        }
    }
    Ok(count)
}

/// `_leftovers_line`: for a project linked to a store folder, the files its own `.memory/` still holds.
pub(super) fn leftovers_line(project: &Path, folder: &Path) -> Result<Option<String>, Unsupported> {
    let local = project.join(crate::memories::PROJECT_DIR);
    if folder == local {
        return Ok(None);
    }
    Ok(match leftovers(&local)? {
        0 => None,
        n => Some(format!(
            "{n} files are left behind in this project's .memory/; mem projects link brings them in."
        )),
    })
}

/// `parents_line`.
pub(super) fn parents_line(folders: &Folders, cwd: &Path) -> Result<Option<String>, Unsupported> {
    let found = folders.parents(cwd)?;
    if found.is_empty() {
        return Ok(None);
    }
    let mut listed = Vec::new();
    for (path, label) in found.iter().zip(parent_labels(&found)) {
        let name = label.strip_prefix("parent: ").unwrap_or(&label);
        let count = live_file_count(&folders.memory_folder(path)?);
        listed.push(format!("{name} ({})", memories_label(count)));
    }
    Ok(Some(format!(
        "Parent projects: {}; mem search includes them.",
        listed.join(", ")
    )))
}

/// `children_line`.
pub(super) fn children_line(
    folders: &Folders,
    project: &Path,
) -> Result<Option<String>, Unsupported> {
    let reachable: Vec<(String, usize)> = folders
        .reachable_children(project)?
        .into_iter()
        .map(|c| (c.name, live_file_count(&c.folder)))
        .collect();
    if reachable.is_empty() {
        return Ok(None);
    }
    if reachable.len() <= CHILDREN_LISTED {
        let listed: Vec<String> = reachable
            .iter()
            .map(|(name, n)| format!("{name} ({})", memories_label(*n)))
            .collect();
        return Ok(Some(format!(
            "Child projects: {}; mem search --children <query> reads them.",
            listed.join(", ")
        )));
    }
    let total: usize = reachable.iter().map(|(_, n)| n).sum();
    Ok(Some(format!(
        "{} child projects with {} in all; mem projects children lists them.",
        reachable.len(),
        memories_label(total)
    )))
}
