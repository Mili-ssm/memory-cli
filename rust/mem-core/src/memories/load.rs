//! Finding the memory files of a folder and loading them (`memories/parse.py`: `load_memories`, `_memory_paths`).

use super::parse::{failure_text, parse_text};
use super::{Memory, Scope};
use crate::files::{self, MAX_FILE_BYTES};
use std::path::Path;

/// `Path.stem` of a `.md` file name: the name without the suffix, except that `.md` alone is all stem.
fn stem(name: &str) -> &str {
    if name.len() == 3 {
        name
    } else {
        &name[..name.len() - 3]
    }
}

fn read(path: &Path, scope: Scope, handle: &str) -> Memory {
    match files::read_text_bounded(path, MAX_FILE_BYTES, scope == Scope::Global) {
        Ok(text) => parse_text(scope, handle, &text),
        Err(failure) => {
            let mut broken = Memory::base(scope, handle);
            broken.error = Some(failure_text(failure.name, &failure.message));
            broken
        }
    }
}

/// The memories of `folder`, in file-stem order; none when it is missing, and for a project scope when the folder
/// itself is a symlink. A project file that is a symlink is skipped.
#[must_use]
pub fn load_memories(folder: &Path, scope: Scope) -> Vec<Memory> {
    if !files::is_dir(folder) || (scope == Scope::Project && files::is_link(folder)) {
        return Vec::new();
    }
    let mut found: Vec<_> = files::glob_suffix(folder, ".md")
        .into_iter()
        .filter(|(_, path)| {
            files::is_file(path) && !(scope == Scope::Project && files::is_link(path))
        })
        .collect();
    found.sort_by(|(a, _), (b, _)| stem(a).cmp(stem(b)));
    found
        .iter()
        .map(|(name, path)| read(path, scope, stem(name)))
        .collect()
}

/// The canonical JSON the differential tests compare: an array of the records, field by field.
///
/// # Panics
/// Never: a record holds only strings, lists and options.
#[must_use]
pub fn to_json(memories: &[Memory]) -> String {
    serde_json::to_string(memories).expect("a memory serializes")
}

#[cfg(test)]
mod tests {
    use super::stem;

    #[test]
    fn stem_follows_pathlib() {
        assert_eq!(stem("a.md"), "a");
        assert_eq!(stem("a.b.md"), "a.b");
        assert_eq!(stem(".md"), ".md");
        assert_eq!(stem("..md"), ".");
    }
}
