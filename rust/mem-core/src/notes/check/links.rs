//! Rule 6 of `notes/check.py`: relative links resolve to existing files (`links.rule_links`, `_markdown_files`).

use super::unread;
use super::{Context, Problem};
use crate::files;
use crate::notes::Stop;
use crate::notes::discover::read_text;
use crate::notes::search::links::relative_links;
use crate::parallel;
use std::path::{Path, PathBuf};

const PROJECTS_DIR: &str = "projects";

/// Whether a folder of the walk is skipped: hidden, an investigation's `code/`, the test fixtures of `tools/` and
/// the linked projects' memories (which are not notes).
fn skipped(parts: &[String], name: &str) -> bool {
    name.starts_with('.')
        || (parts.len() == 2 && parts[0] == "research" && name == "code")
        || (parts == ["tools", "tests"] && name == "fixtures")
        || (parts.is_empty() && name == PROJECTS_DIR)
}

/// `sorted(names)`: by code point, as Python sorts.
fn by_code_points(entries: &mut [(String, PathBuf)]) {
    entries.sort_by(|a, b| files::code_points(&a.0).cmp(files::code_points(&b.0)));
}

/// `os.walk` top-down: the files of a folder in sorted order, then each subfolder in sorted order.
fn walk(dir: &Path, parts: &mut Vec<String>, found: &mut Vec<PathBuf>) -> Result<(), Stop> {
    let entries = std::fs::read_dir(dir).map_err(|error| unread(dir, &error))?;
    let (mut folders, mut markdown) = (Vec::new(), Vec::new());
    for entry in entries {
        let entry = entry.map_err(|error| unread(dir, &error))?;
        let name = files::name_text(&entry.file_name())
            .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
        let path = entry.path();
        if files::is_dir(&path) {
            if !skipped(parts, &name) {
                folders.push((name, path));
            }
        } else if name.as_bytes().ends_with(b".md") && !name.starts_with('.') {
            markdown.push((name, path));
        }
    }
    by_code_points(&mut markdown);
    by_code_points(&mut folders);
    found.extend(markdown.into_iter().map(|(_, path)| path));
    for (name, path) in folders {
        if files::is_link(&path) {
            continue;
        }
        parts.push(name);
        walk(&path, parts, found)?;
        parts.pop();
    }
    Ok(())
}

/// The Markdown files of the store that can hold links, below `root`, in the order Python walks them.
pub(in crate::notes) fn markdown_files(root: &Path) -> Result<Vec<PathBuf>, Stop> {
    let mut found = Vec::new();
    walk(root, &mut Vec::new(), &mut found)?;
    Ok(found)
}

/// A target that only Windows would resolve (a drive, a backslash).
fn windows_odd(file_part: &str) -> bool {
    cfg!(windows) && file_part.contains([':', '\\'])
}

/// Whether the rule of broken links judges the links of `text` as Python does (none reads differently).
pub(in crate::notes) fn text_is_judged(text: &str) -> bool {
    !relative_links(text, false)
        .iter()
        .any(|link| windows_odd(&link.file_part))
}

fn exists(folder: &Path, file_part: &str) -> bool {
    !file_part.contains('\0') && folder.join(file_part).exists()
}

pub(super) fn broken(context: &Context, out: &mut Vec<Problem>) -> Result<(), Stop> {
    for found in parallel::map(&markdown_files(context.root)?, |path| {
        broken_in(context.root, path)
    }) {
        out.extend(found?);
    }
    Ok(())
}

/// The broken links of one file; none for a file that is not text.
fn broken_in(root: &Path, path: &Path) -> Result<Vec<Problem>, Stop> {
    let mut out = Vec::new();
    let Ok(text) = read_text(path) else {
        return Ok(out);
    };
    let parts: Vec<_> = path
        .strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    let rel = parts.join("/");
    let folder = path.parent().unwrap_or(root);
    for link in relative_links(&text, false) {
        // a drive or a backslash names no file on the other systems the store is used from
        if windows_odd(&link.file_part) || !exists(folder, &link.file_part) {
            out.push(Problem::new(
                &rel,
                link.line,
                format!(
                    "broken link {}: fix the path or remove the link",
                    link.target
                ),
            ));
        }
    }
    Ok(out)
}
