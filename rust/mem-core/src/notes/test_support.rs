//! Helpers shared by the unit tests of the notes modules.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Writes `text` at `rel` under `root`, creating the folders in between.
pub(crate) fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A store with the marker, the topic `a` and `files`.
pub(crate) fn write_store(root: &Path, files: &[(&str, &str)]) {
    write(root, crate::config::STORE_MARKER, "{}\n");
    write(root, "topics.yaml", "a: {}\n");
    for (rel, text) in files {
        write(root, rel, text);
    }
}

/// Every file below `root` with its bytes, and every folder.
pub(crate) fn files_below(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_below(&path));
            found.insert(path, None);
        } else {
            let bytes = std::fs::read(&path).unwrap();
            found.insert(path, Some(bytes));
        }
    }
    found
}
