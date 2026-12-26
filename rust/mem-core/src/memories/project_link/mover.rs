//! Moving a project's `.memory/` into its folder in the store (`memories/project_move.py::into_store`): per file,
//! copy under a temporary name, compare bytes, rename into place, then delete the source. A source is never removed
//! before its bytes are verified at the target.

use super::settings::{self, Local, Merge};
use crate::memories::project_link::PROJECT_FILE;
use crate::platform::files::replace;
use crate::platform::store_write::CURATION_LOG;
use std::io;
use std::path::{Path, PathBuf};

const TEMP_SUFFIX: &str = ".mem-move.tmp";
const MAX_FILE_BYTES: u64 = 1024 * 1024;
pub(super) const MAX_NAME_BYTES: usize = 200;
const DIFFERS: &str = "differs from the store's, which was kept";

/// A file of a folder by its names from the folder down.
pub(super) type Rel = Vec<String>;

/// What a move did, as folder-relative paths with `/`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Report {
    pub moved: usize,
    pub skipped: usize,
    pub renamed: Vec<(String, String)>,
    pub left: Vec<(String, &'static str)>,
    pub ignored: Vec<String>,
    /// `merged`: what the project's settings did to a file the store already had.
    pub merged: Vec<(String, Merge)>,
    /// `unknown_keys`: the keys of a repository's settings that are dropped.
    pub dropped: Vec<(String, Vec<String>)>,
}

/// A move that stopped at one file: its name and the system's reason.
#[derive(Debug)]
pub(super) struct Interrupted {
    pub rel: String,
    pub error: io::Error,
}

/// Why a folder cannot be walked as Python walks it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Unsafe {
    /// Python refuses with this line (`UnsafePathError`): a symlink or a special file.
    Refuse(String),
    /// A name that is not UTF-8 or a folder that cannot be read: the line that says which.
    Unreadable(String),
}

/// `_files` and `refuse_unsafe`: the regular files under `root`, sorted, and whether a temporary file of a killed
/// move is among them. A symlink or special file anywhere is [`Unsafe::Refuse`] with Python's line, for the first
/// one the directory lists.
pub(super) fn tree(root: &Path) -> Result<(Vec<Rel>, bool), Unsafe> {
    let mut found: Vec<Rel> = Vec::new();
    let mut temporaries = false;
    let mut stack: Vec<(PathBuf, Rel)> = vec![(root.to_owned(), Vec::new())];
    while let Some((folder, rel)) = stack.pop() {
        let unreadable = |why: &str| {
            Unsafe::Unreadable(format!("{} {why}; nothing was moved.", folder.display()))
        };
        for entry in std::fs::read_dir(&folder).map_err(|_| unreadable("cannot be read"))? {
            let entry = entry.map_err(|_| unreadable("cannot be read"))?;
            let kind = entry
                .file_type()
                .map_err(|_| unreadable("cannot be read"))?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| unreadable("holds a name that is not UTF-8"))?;
            if kind.is_symlink() {
                return Err(Unsafe::Refuse(format!(
                    "{} is a symlink",
                    entry.path().display()
                )));
            }
            let mut inner = rel.clone();
            inner.push(name.clone());
            if kind.is_dir() {
                stack.push((entry.path(), inner));
            } else if kind.is_file() {
                if name.ends_with(TEMP_SUFFIX) {
                    temporaries = true;
                } else {
                    found.push(inner);
                }
            } else {
                return Err(Unsafe::Refuse(format!(
                    "{} is not a regular file",
                    entry.path().display()
                )));
            }
        }
    }
    found.sort();
    Ok((found, temporaries))
}

/// `remove_temporaries`: the `*.mem-move.tmp` files a killed move left under `root`.
fn remove_temporaries(root: &Path) {
    let mut stack = vec![root.to_owned()];
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() && entry.file_name().to_string_lossy().ends_with(TEMP_SUFFIX) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// `PurePath.suffix`.
fn suffix(name: &str) -> &str {
    match name.rfind('.') {
        Some(at) if at > 0 && at + 1 < name.len() => &name[at..],
        _ => "",
    }
}

fn is_memory(rel: &[String]) -> bool {
    matches!(rel, [name] if suffix(name) == ".md" && !name.starts_with('.'))
}

/// `_allowed`: the files a project folder holds.
fn allowed(rel: &[String]) -> bool {
    match rel {
        [name] => {
            suffix(name) == ".md"
                || [PROJECT_FILE, "workspace.toml", CURATION_LOG].contains(&name.as_str())
        }
        [first, .., last] => first == "syntheses" && suffix(last) == ".md",
        [] => false,
    }
}

fn copy_verified(source: &Path, target: &Path) -> io::Result<()> {
    let parent = target.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let temp = parent.join(format!(".{name}.{}{TEMP_SUFFIX}", std::process::id()));
    let done = std::fs::copy(source, &temp)
        .and_then(|_| {
            if std::fs::read(&temp)? == std::fs::read(source)? {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "{}: the copy differs from {}",
                    target.display(),
                    source.display()
                )))
            }
        })
        .and_then(|()| replace(&temp, target));
    if done.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    done
}

/// `_next_names`: `stem-2.suffix`, `stem-3.suffix` ...
fn next_names(name: &str) -> impl Iterator<Item = String> + '_ {
    let end = name.len() - suffix(name).len();
    (2..).map(move |n| format!("{}-{n}{}", &name[..end], &name[end..]))
}

/// `_clash`: settle a file whose name exists at the target; true when the source may go.
fn clash(
    source: &Path,
    target_root: &Path,
    rel: &[String],
    report: &mut Report,
) -> io::Result<bool> {
    let key = rel.join("/");
    let data = std::fs::read(source)?;
    if std::fs::read(
        rel.iter()
            .fold(target_root.to_owned(), |p, part| p.join(part)),
    )? == data
    {
        report.skipped += 1;
        return Ok(true);
    }
    if !is_memory(rel) {
        report.left.push((key, DIFFERS));
        return Ok(false);
    }
    for name in next_names(&rel[0]) {
        let candidate = target_root.join(&name);
        if !candidate.exists() {
            copy_verified(source, &candidate)?;
            report.renamed.push((key, name));
            return Ok(true);
        }
        if std::fs::read(&candidate)? == data {
            report.skipped += 1;
            return Ok(true);
        }
    }
    Ok(false)
}

/// `_place`: put one file at the target; true when the source may go.
pub(super) fn place(
    source_root: &Path,
    target_root: &Path,
    rel: &[String],
    report: &mut Report,
) -> io::Result<bool> {
    let key = rel.join("/");
    let source = rel
        .iter()
        .fold(source_root.to_owned(), |p, part| p.join(part));
    let target = rel
        .iter()
        .fold(target_root.to_owned(), |p, part| p.join(part));
    if !allowed(rel) {
        report.ignored.push(key);
        return Ok(false);
    }
    if std::fs::metadata(&source)?.len() > MAX_FILE_BYTES {
        report.left.push((key, "is larger than 1024 KiB"));
        return Ok(false);
    }
    if target.exists() {
        return clash(source.as_path(), target_root, rel, report);
    }
    copy_verified(&source, &target)?;
    report.moved += 1;
    Ok(true)
}

/// `_merge_project_file`: the project's settings into the store's file; true when the source may go.
fn place_settings(folder: &Path, project_file: &Local, report: &mut Report) -> io::Result<bool> {
    let Local::Readable { added, dropped } = project_file else {
        report
            .left
            .push((PROJECT_FILE.to_owned(), settings::UNREADABLE));
        return Ok(false);
    };
    if !dropped.is_empty() {
        report
            .dropped
            .push((PROJECT_FILE.to_owned(), dropped.clone()));
    }
    let done = settings::merge_into(&folder.join(PROJECT_FILE), added)?;
    if let Some(note) = done.merged {
        report.merged.push((PROJECT_FILE.to_owned(), note));
    }
    if done.moved {
        report.moved += 1;
    } else {
        report.skipped += 1;
    }
    Ok(true)
}

/// `_remove_empty`: the empty folders under `root`, deepest first, then `root` when nothing is left in it.
fn remove_empty(root: &Path) {
    let mut folders = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                stack.push(entry.path());
                folders.push(entry.path());
            }
        }
    }
    folders.sort();
    for folder in folders.iter().rev() {
        let _ = std::fs::remove_dir(folder);
    }
    let _ = std::fs::remove_dir(root);
}

/// `into_store`: move the files of `local` (given, sorted) into `folder`, which exists. A source folder goes when
/// nothing is left in it.
///
/// # Errors
/// [`Interrupted`] at the first file that failed; the move can be run again.
pub(super) fn into_store(
    local: &Path,
    folder: &Path,
    found: &[Rel],
    project_file: &Local,
) -> Result<Report, Interrupted> {
    let mut report = Report::default();
    remove_temporaries(folder);
    for rel in found {
        let placed = if rel.as_slice() == [PROJECT_FILE] {
            place_settings(folder, project_file, &mut report)
        } else {
            place(local, folder, rel, &mut report)
        };
        let moved = placed.map_err(|error| Interrupted {
            rel: rel.join("/"),
            error,
        })?;
        if moved {
            let source = rel.iter().fold(local.to_owned(), |p, part| p.join(part));
            std::fs::remove_file(source).map_err(|error| Interrupted {
                rel: rel.join("/"),
                error,
            })?;
        }
    }
    remove_empty(local);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::{allowed, is_memory, next_names, suffix};

    fn rel(path: &str) -> Vec<String> {
        path.split('/').map(str::to_owned).collect()
    }

    #[test]
    fn a_project_folder_holds_memories_settings_and_syntheses() {
        for ok in [
            "a.md",
            ".h.md",
            "workspace.toml",
            ".curation-log",
            "syntheses/s.md",
            "syntheses/x/y.md",
        ] {
            assert!(allowed(&rel(ok)), "{ok}");
        }
        for no in [
            ".gitignore",
            "a.txt",
            ".md",
            "other/a.md",
            "syntheses/s.txt",
            "notes/a/b",
        ] {
            assert!(!allowed(&rel(no)), "{no}");
        }
        assert!(is_memory(&rel("a.md")) && !is_memory(&rel(".h.md")) && !is_memory(&rel("s/a.md")));
    }

    #[test]
    fn the_next_names_number_before_the_suffix() {
        assert_eq!(
            next_names("a.md").take(2).collect::<Vec<_>>(),
            ["a-2.md", "a-3.md"]
        );
        assert_eq!(suffix("a.tar.md"), ".md");
        assert_eq!(suffix(".md"), "");
        assert_eq!(suffix("a."), "");
    }
}
