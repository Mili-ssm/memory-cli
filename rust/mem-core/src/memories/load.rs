//! Finding the memory files of a folder and loading them (`memories/parse.py`: `load_memories`, `_memory_paths`).

use super::parse::parse_text;
use super::{Memory, Scope};
use crate::files::{self, MAX_FILE_BYTES};
use crate::parallel;
use crate::platform::safe_io::read_text_bounded;
use std::path::{Path, PathBuf};

/// `Path.stem` of a `.md` file name: the name without the suffix, except that `.md` alone is all stem.
pub(super) fn stem(name: &str) -> &str {
    if name.len() == 3 {
        name
    } else {
        &name[..name.len() - 3]
    }
}

/// `children.live_file_count`: the top-level `*.md` entries that are not dot files, by name.
pub(crate) fn live_file_count(folder: &Path) -> usize {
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

pub(super) fn read(path: &Path, scope: Scope, handle: &str) -> Memory {
    let mut memory = match read_text_bounded(path, MAX_FILE_BYTES, scope == Scope::Global) {
        Ok(text) => parse_text(scope, handle, &text),
        Err(failure) => Memory::failed(scope, handle, &failure),
    };
    memory.path = Some(path.to_path_buf());
    memory
}

fn loadable(folder: &Path, scope: Scope) -> bool {
    files::is_dir(folder) && !(scope == Scope::Project && files::is_link(folder))
}

fn paths_in(names: Vec<(String, PathBuf)>, scope: Scope) -> Vec<(String, PathBuf)> {
    let mut found: Vec<_> = names
        .into_iter()
        .filter(|(_, path)| {
            files::is_file(path) && !(scope == Scope::Project && files::is_link(path))
        })
        .collect();
    found.sort_by(|(a, _), (b, _)| files::code_points(stem(a)).cmp(files::code_points(stem(b))));
    found
}

/// The memories of `folder`, in file-stem order; none when it is missing, and for a project scope when the folder
/// itself is a symlink. A project file that is a symlink is skipped.
#[must_use]
pub fn load_memories(folder: &Path, scope: Scope) -> Vec<Memory> {
    load_memories_within(folder, scope, usize::MAX, || false).unwrap_or_default()
}

/// `load_memories_within`: like `load_memories`, but `None` (nothing loaded) when the folder holds more than
/// `max_files` `*.md` files, counted before any is read, or when `out_of_time` says so between two files. The files
/// of a large folder are read on several threads, each asking `out_of_time` before its next one.
#[must_use]
pub fn load_memories_within(
    folder: &Path,
    scope: Scope,
    max_files: usize,
    out_of_time: impl Fn() -> bool + Sync,
) -> Option<Vec<Memory>> {
    if !loadable(folder, scope) {
        return Some(Vec::new());
    }
    let names = files::glob_suffix(folder, ".md").unwrap_or_default();
    if names.len() > max_files {
        return None;
    }
    parallel::map_unless(&paths_in(names, scope), out_of_time, |(name, path)| {
        read(path, scope, stem(name))
    })
}

/// The canonical JSON the differential tests compare: an array of the records, field by field.
///
/// # Panics
/// Never: a record holds only strings, lists and options.
#[must_use]
pub fn to_json(memories: &[Memory]) -> String {
    files::escape_json(&serde_json::to_string(memories).expect("a memory serializes"))
}

#[cfg(test)]
mod tests {
    use super::{Scope, load_memories, stem};

    #[test]
    fn a_folder_large_enough_for_several_threads_loads_in_name_order() {
        let folder = tempfile::tempdir().expect("folder");
        let names: Vec<String> = (0..150).map(|n| format!("m-{n:03}")).collect();
        for name in names.iter().rev() {
            let text = format!("---\nkind: lesson\nclaim: Claim {name}.\n---\n");
            std::fs::write(folder.path().join(format!("{name}.md")), text).expect("record");
        }
        let found = load_memories(folder.path(), Scope::Global);
        let handles: Vec<&str> = found.iter().map(|m| m.handle.as_str()).collect();
        assert_eq!(handles, names);
        assert!(found.iter().all(|m| m.claim.contains(&m.handle)));
    }

    #[test]
    fn stem_follows_pathlib() {
        assert_eq!(stem("a.md"), "a");
        assert_eq!(stem("a.b.md"), "a.b");
        assert_eq!(stem(".md"), ".md");
        assert_eq!(stem("..md"), ".");
    }
}
