//! Mirrors `memory_cli/core/auto_state.py` as far as the run lock goes: where the automatic curation run of a store
//! keeps its lock, and whether a run holds it now.

use crate::files::resolve;
use crate::platform::locks;
use sha1::{Digest, Sha1};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// `auto_state.auto_dir`: the folder of the curation run of a store.
#[must_use]
pub fn auto_dir(data: &Path, store: &Path) -> PathBuf {
    let digest = Sha1::digest(resolve(store).to_string_lossy().as_bytes());
    let name = digest.iter().take(6).fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    });
    data.join("auto").join(name)
}

/// `auto_state.run_lock_held`: true while a run holds the lock. Reads only; any doubt answers false.
#[must_use]
pub fn run_lock_held(data: Option<&Path>, store: &Path) -> bool {
    data.is_some_and(|data| locks::is_held(&auto_dir(data, store).join("run.lock")))
}
