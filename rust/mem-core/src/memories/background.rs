//! What a background pass reads of a project besides its records: the `lapsed` lifetime in force and the key that names
//! it in a sighting.

use super::Scope;
use super::curation::project_key;
use super::lifetimes::{layers, merged};
use crate::config::{Env, resolve_store};
use crate::files::resolve;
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

/// `locations.project_key`: the hash of the resolved path that names a project in a sighting.
#[must_use]
pub fn sighting_key(project: &Path) -> String {
    let resolved = resolve(project);
    project_key(&resolved).unwrap_or_else(|| crate::files::store_hash(&resolved.to_string_lossy()))
}
