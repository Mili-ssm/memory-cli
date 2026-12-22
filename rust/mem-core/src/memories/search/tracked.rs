//! Which records of a parent or child project Python marks `from repository` (`parents.marked_tracked`,
//! `locations.tracked_memories`, `mark_repository`): the ones git tracks in the project's `.memory/` folder, because
//! a repository's author is not the reader.

use super::super::locations::tracked_listing;
use crate::files::is_link;
use std::collections::HashSet;
use std::path::Path;

const MEMORY_DIR: &str = ".memory";

/// What `marked_tracked` marks in one project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Marks {
    /// No record: no `.git` above the project, or the memories are not in its repository.
    None,
    /// Every record: `.memory` is a symlink, a gitlink or its own repository, or git cannot say.
    All,
    /// The records whose handle git tracks.
    Handles(HashSet<String>),
}

impl Marks {
    /// Whether the record with `handle` is marked.
    #[must_use]
    pub fn marks(&self, handle: &str) -> bool {
        match self {
            Marks::None => false,
            Marks::All => true,
            Marks::Handles(tracked) => tracked.contains(handle),
        }
    }
}

/// `_git_above`.
pub(in crate::memories) fn git_above(project: &Path) -> bool {
    project.ancestors().any(|p| p.join(".git").exists())
}

/// The handles of the `.md` files directly in `.memory/` among the listed paths (`None` for a gitlink, which lists
/// as the folder itself).
fn handles(listing: &[u8]) -> Option<HashSet<String>> {
    let mut found = HashSet::new();
    for raw in listing.split(|b| *b == 0).filter(|n| !n.is_empty()) {
        let name = String::from_utf8_lossy(raw);
        if name == MEMORY_DIR {
            return None;
        }
        if let Some(file) = name.strip_prefix(".memory/")
            && let Some(stem) = file.strip_suffix(".md")
            && !stem.is_empty()
            && !file.contains('/')
        {
            found.insert(stem.to_owned());
        }
    }
    Some(found)
}

/// What `tracked_memories` says of `project`, whose memory folder is its own `.memory/` (`in_repository`; a linked
/// project marks nothing). `failed` is what git missing, failing or timing out means.
fn tracked(project: &Path, in_repository: bool, failed: Marks) -> Marks {
    if !in_repository {
        return Marks::None;
    }
    let folder = project.join(MEMORY_DIR);
    if is_link(&folder) || folder.join(".git").exists() {
        return Marks::All;
    }
    match tracked_listing(project) {
        None => failed,
        Some(listing) => handles(&listing).map_or(Marks::All, Marks::Handles),
    }
}

/// `marked_tracked` for `project` (search's parents and children): no `.git` above marks nothing, and git failing
/// marks every record (`failed=None`).
#[must_use]
pub fn marks_of(project: &Path, in_repository: bool) -> Marks {
    if !git_above(project) {
        return Marks::None;
    }
    tracked(project, in_repository, Marks::All)
}

/// `tracked_memories(project)` as session start calls it, with the default `failed=frozenset()`: git missing,
/// failing or timing out marks nothing. It does not look for a `.git` above first.
#[must_use]
pub fn marks_at_start(project: &Path, in_repository: bool) -> Marks {
    tracked(project, in_repository, Marks::None)
}

#[cfg(test)]
mod tests {
    use super::handles;

    #[test]
    fn only_markdown_files_directly_in_the_folder_count() {
        let listed =
            b".memory/a.md\0.memory/b.txt\0.memory/sub/c.md\0.memory/.md\0.memory/d.e.md\0";
        let found = handles(listed).expect("not a gitlink");
        let mut names: Vec<_> = found.into_iter().collect();
        names.sort();
        assert_eq!(names, ["a", "d.e"]);
        assert_eq!(handles(b".memory\0"), None);
    }
}
