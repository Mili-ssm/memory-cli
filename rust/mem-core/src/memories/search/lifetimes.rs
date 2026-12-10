//! The `forget_after` lifetime in force for a memory (`memories/lifetimes.py`, `commands/common.py::memory_lifetimes`).
//! Search reads no other lifetime. A bad or unreadable settings file is skipped, as there; problems are not printed.

use crate::config::Env;
use crate::memories::lifetimes::{FORGET_AFTER_DAYS, PROJECT_FILE, layers};
use crate::memories::{Memory, Scope};
use std::path::Path;

const PROJECTS_DIR: &str = "projects";

/// `forget_after` in days; `None` is for ever.
pub(crate) type ForgetAfter = Option<i64>;

/// The effective `forget_after`: the first layer that sets a valid one, from project (project memories only),
/// user, store. A layer with a problem still counts for what is valid in it.
fn load_for(env: &Env, store: Option<&Path>, folder: Option<&Path>, scope: Scope) -> ForgetAfter {
    layers(env, store, folder, scope)
        .find_map(|layer| {
            layer
                .entries
                .into_iter()
                .find_map(|(key, days)| (key == "forget_after").then_some(days))
        })
        .unwrap_or(Some(FORGET_AFTER_DAYS))
}

/// `memory_lifetimes(args, m).of("forget_after")`: the user and store settings for a global memory; for a project
/// memory those of its own folder, and the built-in table when the folder is not a project folder.
pub(crate) fn forget_after_of(env: &Env, store: Option<&Path>, memory: &Memory) -> ForgetAfter {
    if memory.scope == Scope::Global {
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
    use super::load_for;
    use crate::config::Env;
    use crate::memories::Scope;

    fn forget_after_of(settings: &str) -> Option<i64> {
        let store = tempfile::tempdir().expect("tempdir");
        let config = tempfile::tempdir().expect("tempdir");
        let env = Env::from_pairs([("XDG_CONFIG_HOME", config.path().to_str().expect("utf-8"))]);
        std::fs::write(store.path().join("mem-store.yaml"), settings).expect("written");
        load_for(&env, Some(store.path()), None, Scope::Global)
    }

    #[test]
    fn a_layer_sets_forget_after_only_when_valid() {
        assert_eq!(
            forget_after_of("lifetimes:\n  forget_after: 90\n"),
            Some(90)
        );
        assert_eq!(forget_after_of("lifetimes:\n  forget_after: none\n"), None);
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
            assert_eq!(forget_after_of(bad), Some(60), "{bad:?}");
        }
        assert_eq!(
            forget_after_of("lifetimes:\n  forget_after: 36500\n"),
            Some(36500)
        );
        assert_eq!(
            forget_after_of("lifetimes:\n  bogus: 1\n  forget_after: 9\n"),
            Some(9)
        );
    }

    #[test]
    fn a_crlf_settings_file_is_read_as_on_lf() {
        assert_eq!(
            forget_after_of("lifetimes:\r\n  forget_after: 9\r\n"),
            Some(9)
        );
    }
}
