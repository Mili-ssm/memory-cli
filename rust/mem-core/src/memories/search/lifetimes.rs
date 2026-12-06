//! The `forget_after` lifetime in force for a memory (`memories/lifetimes.py`, `commands/common.py::memory_lifetimes`).
//! Search reads no other lifetime. A bad or unreadable settings file is skipped, as there; problems are not printed.

use crate::config::{Env, config_dir};
use crate::memories::{Memory, Scope};
use crate::platform::safe_io::read_bounded;
use crate::yaml::{Profile, Value, load};
use std::path::Path;

const FORGET_AFTER_DAYS: i64 = 60;
const MAX_DAYS: i64 = 36500;
const PROJECT_FILE: &str = "mem-project.yaml";
const USER_FILE: &str = "settings.yaml";
const STORE_MARKER: &str = "mem-store.yaml";
const PROJECTS_DIR: &str = "projects";
/// `project_file.MAX_BYTES`: a settings file from a cloned repository is not read when larger.
const MAX_BYTES: u64 = 4 * 1024;

/// `forget_after` in days; `None` is for ever.
pub(super) type ForgetAfter = Option<i64>;

fn read_small(path: &Path) -> Option<String> {
    String::from_utf8(read_bounded(path, MAX_BYTES, false).ok()?).ok()
}

fn lookup<'a>(map: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Map(pairs) = map else { return None };
    pairs
        .iter()
        .find_map(|(k, v)| (*k == Value::Str(key.to_owned())).then_some(v))
}

/// The valid `lifetimes.forget_after` of one settings text: `Some(None)` for `none`, `Some(Some(days))` for a whole
/// number of days from 1 to 36500, `None` when the text sets no valid one.
fn layer(text: &str) -> Option<ForgetAfter> {
    let doc = load(text, Profile::Safe).ok()?;
    match lookup(lookup(&doc, "lifetimes")?, "forget_after")? {
        Value::Str(word) if word == "none" => Some(None),
        Value::Int(digits) => digits
            .parse::<i64>()
            .ok()
            .filter(|days| (1..=MAX_DAYS).contains(days))
            .map(Some),
        _ => None,
    }
}

/// The effective `forget_after`: the first valid value from project (project memories only), user, store.
fn load_for(env: &Env, store: Option<&Path>, folder: Option<&Path>, scope: Scope) -> ForgetAfter {
    let project = (scope == Scope::Project)
        .then(|| folder.map(|f| f.join(PROJECT_FILE)))
        .flatten();
    let user = config_dir(env).map(|base| base.join(USER_FILE));
    let store = store.map(|s| s.join(STORE_MARKER));
    [project, user, store]
        .into_iter()
        .flatten()
        .find_map(|path| layer(&read_small(&path)?))
        .unwrap_or(Some(FORGET_AFTER_DAYS))
}

/// `memory_lifetimes(args, m).of("forget_after")`: the user and store settings for a global memory; for a project
/// memory those of its own folder, and the built-in table when the folder is not a project folder.
pub(super) fn forget_after_of(env: &Env, store: Option<&Path>, memory: &Memory) -> ForgetAfter {
    if memory.scope == Scope::Global.name() {
        return load_for(env, store, None, Scope::Global);
    }
    let Some(folder) = memory.path.as_deref().and_then(Path::parent) else {
        return Some(FORGET_AFTER_DAYS);
    };
    let in_linked_folder = store.is_some_and(|s| folder.parent() == Some(&s.join(PROJECTS_DIR)));
    let is_project_folder = folder
        .file_name()
        .is_some_and(|n| n == crate::memories::PROJECT_DIR)
        || crate::files::is_file(&folder.join(PROJECT_FILE))
        || in_linked_folder;
    if is_project_folder {
        load_for(env, store, Some(folder), Scope::Project)
    } else {
        Some(FORGET_AFTER_DAYS)
    }
}

#[cfg(test)]
mod tests {
    use super::layer;

    #[test]
    fn a_layer_sets_forget_after_only_when_valid() {
        assert_eq!(layer("lifetimes:\n  forget_after: 90\n"), Some(Some(90)));
        assert_eq!(layer("lifetimes:\n  forget_after: none\n"), Some(None));
        for bad in [
            "lifetimes:\n  forget_after: 0\n",
            "lifetimes:\n  forget_after: 36501\n",
            "lifetimes:\n  forget_after: 1.5\n",
            "lifetimes:\n  forget_after: true\n",
            "lifetimes:\n  forget_after: 99999999999999999999999\n",
            "lifetimes:\n  state: 5\n",
            "lifetimes: [1]\n",
            "- a\n",
            "lifetimes: {forget_after: 3\n",
            "",
        ] {
            assert_eq!(layer(bad), None, "{bad:?}");
        }
        assert_eq!(
            layer("lifetimes:\n  forget_after: 36500\n"),
            Some(Some(36500))
        );
    }
}
