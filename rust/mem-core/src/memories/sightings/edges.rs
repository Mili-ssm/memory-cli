//! `parents.edge_entries`: the `project <key> under <key>` entries a transcript record's sources lack.

use super::sighting;
use crate::config::Env;
use crate::files::{resolve, store_hash};
use crate::memories::command::{Outcome, defer_unported};
use crate::memories::search::Folders;
use std::path::Path;
use std::time::Duration;

/// `parents.NESTED_MIN_KEYS`: an edge joins two project keys.
const NESTED_MIN_KEYS: usize = 2;
/// `parents.GIT_TIMEOUT`.
const GIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Where the command runs: the environment, the sandbox flag and the current folder `edge_entries` reads.
pub(in crate::memories) struct Place<'a> {
    pub(in crate::memories) env: &'a Env,
    pub(in crate::memories) sandboxed: bool,
    pub(in crate::memories) cwd: &'a Path,
}

/// `project_key`: the first 12 hex characters of the SHA-1 of the resolved path.
fn project_key(path: &Path) -> Result<String, Outcome> {
    let resolved = resolve(path);
    let Some(text) = resolved.to_str() else {
        return defer_unported("a project path that is not UTF-8");
    };
    Ok(store_hash(text))
}

/// `parents.edge_entries`: for each project key the sightings name, the parents of its folder (found through the
/// registry and the current project) that are also named, as `project <key> under <key>` entries.
pub(in crate::memories) fn edge_entries(
    place: &Place,
    folders: &Folders,
    sources: &[String],
) -> Result<Vec<String>, Outcome> {
    let mut keys: Vec<String> = Vec::new();
    for key in sources.iter().filter_map(|s| sighting(s)?.1) {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    if keys.len() < NESTED_MIN_KEYS || place.sandboxed {
        return Ok(Vec::new());
    }
    let Ok(current) = folders.project_root(place.cwd, Some(GIT_TIMEOUT)) else {
        return defer_unported("a project root Python resolves with side effects");
    };
    let mut known: Vec<(String, std::path::PathBuf)> = Vec::new();
    for path in folders.registered_paths().into_iter().chain(current) {
        known.push((project_key(&path)?, path));
    }
    let mut out: Vec<String> = Vec::new();
    for key in &keys {
        // a later entry of the same key wins, as in the dictionary Python builds
        let Some((_, folder)) = known.iter().rev().find(|(known_key, _)| known_key == key) else {
            continue;
        };
        let Some(text) = folder.to_str() else {
            return defer_unported("a project path that is not UTF-8");
        };
        let mut env: Env = place.env.clone();
        env.set("MEM_PROJECT", text);
        let Ok(parents) = Folders::new(&env, place.sandboxed).and_then(|own| own.parents(folder))
        else {
            return defer_unported("parents Python reads differently");
        };
        for parent in parents {
            let ancestor = project_key(&parent)?;
            let entry = format!("project {key} under {ancestor}");
            if keys.contains(&ancestor)
                && ancestor != *key
                && !sources.contains(&entry)
                && !out.contains(&entry)
            {
                out.push(entry);
            }
        }
    }
    Ok(out)
}
