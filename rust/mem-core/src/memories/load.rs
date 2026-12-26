//! Finding the memory files of a folder and loading them (`memories/parse.py`: `load_memories`, `_memory_paths`).

use super::parse::parse_text;
use super::{Memory, Scope};
use crate::files::{self, MAX_FILE_BYTES};
use crate::parallel;
use crate::platform::safe_io::read_text_bounded;
use std::collections::HashMap;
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

/// The records one load parsed, each with the text of its file.
#[derive(Default)]
pub(super) struct Parsed(HashMap<PathBuf, (String, Memory)>);

/// The record of `path` and the text it holds; the record of `earlier` when the text is still the same.
fn read_reusing(
    path: &Path,
    scope: Scope,
    handle: &str,
    earlier: &Parsed,
) -> (Option<String>, Memory) {
    let (text, mut memory) = match read_text_bounded(path, MAX_FILE_BYTES, scope == Scope::Global) {
        Ok(text) => {
            let memory = match earlier.0.get(path) {
                Some((old, memory)) if *old == text => memory.clone(),
                _ => {
                    #[cfg(test)]
                    files::parsed::note(path);
                    parse_text(scope, handle, &text)
                }
            };
            (Some(text), memory)
        }
        Err(failure) => (None, Memory::failed(scope, handle, &failure)),
    };
    memory.path = Some(path.to_path_buf());
    (text, memory)
}

pub(super) fn read(path: &Path, scope: Scope, handle: &str) -> Memory {
    read_reusing(path, scope, handle, &Parsed::default()).1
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
    let names = names_in(folder, scope);
    if names.len() > max_files {
        return None;
    }
    parallel::map_unless(&paths_in(names, scope), out_of_time, |(name, path)| {
        read(path, scope, stem(name))
    })
}

fn names_in(folder: &Path, scope: Scope) -> Vec<(String, PathBuf)> {
    if !loadable(folder, scope) {
        return Vec::new();
    }
    files::glob_suffix(folder, ".md").unwrap_or_default()
}

/// [`load_memories`] for a folder that may have been loaded into `parsed` before: every file is read again, and
/// only one whose text changed is parsed again. `parsed` then holds this load.
pub(super) fn load_reusing(folder: &Path, scope: Scope, parsed: &mut Parsed) -> Vec<Memory> {
    let paths = paths_in(names_in(folder, scope), scope);
    let found = parallel::map(&paths, |(name, path)| {
        read_reusing(path, scope, stem(name), parsed)
    });
    parsed.0 = paths
        .into_iter()
        .zip(&found)
        .filter_map(|((_, path), (text, memory))| Some((path, (text.clone()?, memory.clone()))))
        .collect();
    found.into_iter().map(|(_, memory)| memory).collect()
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
    use super::{Parsed, Scope, load_memories, load_reusing, stem};
    use crate::files;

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
    fn a_second_load_sees_every_change_and_parses_only_what_changed() {
        let folder = tempfile::tempdir().expect("folder");
        let write = |name: &str, claim: &str| {
            let text = format!("---\nkind: lesson\nclaim: {claim}\n---\n");
            std::fs::write(folder.path().join(name), text).expect("record");
        };
        write("kept.md", "Kept");
        write("changed.md", "Old words");
        write("removed.md", "Removed");
        let mut parsed = Parsed::default();
        load_reusing(folder.path(), Scope::Global, &mut parsed);
        // the same length, so only the bytes tell
        write("changed.md", "New words");
        write("added.md", "Added");
        std::fs::remove_file(folder.path().join("removed.md")).expect("removed");
        let before = files::parsed::below(folder.path());

        let found = load_reusing(folder.path(), Scope::Global, &mut parsed);

        assert_eq!(files::parsed::below(folder.path()) - before, 2);
        assert_eq!(found, load_memories(folder.path(), Scope::Global));
    }

    #[test]
    fn stem_follows_pathlib() {
        assert_eq!(stem("a.md"), "a");
        assert_eq!(stem("a.b.md"), "a.b");
        assert_eq!(stem(".md"), ".md");
        assert_eq!(stem("..md"), ".");
    }
}
