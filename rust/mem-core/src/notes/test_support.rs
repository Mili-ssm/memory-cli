//! Helpers shared by the unit tests of the notes modules.

use std::path::Path;

/// Writes `text` at `rel` under `root`, creating the folders in between.
pub(crate) fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
