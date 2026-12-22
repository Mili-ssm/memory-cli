//! What a background pass reads of a project besides its records: the `lapsed` lifetime in force, the records its
//! repository commits and the key that names it in a sighting.

use super::Scope;
use super::curation::project_key;
use super::lifetimes::{layers, merged};
use super::search::{Marks, git_above, marks_at_start};
use crate::config::{Env, resolve_store};
use crate::files::resolve;
use std::collections::HashSet;
use std::path::Path;

/// `lifetimes.load_background(env, folder, scope).of("lapsed")`: bad entries are skipped.
#[must_use]
pub fn lapsed_days(env: &Env, folder: Option<&Path>, scope: Scope) -> Option<i64> {
    let store = resolve_store(None, env).ok().flatten();
    let found: Vec<_> = layers(env, store.as_deref(), folder, scope).collect();
    merged(&found)
        .into_iter()
        .find(|row| row.key == "lapsed")
        .and_then(|row| row.days)
}

/// `tracked_memories(project)`: the handles git tracks in its `.memory/`; `None` when every one counts as tracked.
/// A linked project (`own_folder` false) and one with no repository have none; git failing marks none.
#[must_use]
pub fn tracked_handles(project: &Path, own_folder: bool) -> Option<HashSet<String>> {
    if !git_above(project) {
        return Some(HashSet::new());
    }
    match marks_at_start(project, own_folder) {
        Marks::None => Some(HashSet::new()),
        Marks::All => None,
        Marks::Handles(handles) => Some(handles),
    }
}

/// `locations.project_key`: the hash of the resolved path that names a project in a sighting.
#[must_use]
pub fn sighting_key(project: &Path) -> String {
    let resolved = resolve(project);
    project_key(&resolved)
        .unwrap_or_else(|| crate::files::store_hash(&resolved.to_string_lossy()))
}
