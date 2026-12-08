//! The plugin-root record (`install.record_root`): `<state dir>/plugin-root` names the plugin folder for a launcher.
//!
//! Python writes it when it differs; this port only checks that no write is due, and a start that would write goes to
//! Python before anything is printed or logged.

use super::super::session_env::prints_as_written;
use mem_core::config::{self, Env};
use mem_core::py::first_line;
use std::path::PathBuf;

const RECORD_NAME: &str = "plugin-root";

/// `resources.plugin_root`: `MEM_PLUGIN_ROOT`, else the folder the record names, when it holds `hooks/`.
fn plugin_root(env: &Env, state: Option<&PathBuf>) -> Option<PathBuf> {
    let recorded = || {
        let bytes = std::fs::read(state?.join(RECORD_NAME)).ok()?;
        let line = first_line(std::str::from_utf8(&bytes).ok()?);
        (!line.is_empty()).then(|| PathBuf::from(line))
    };
    [env.get("MEM_PLUGIN_ROOT").map(PathBuf::from), recorded()]
        .into_iter()
        .flatten()
        .find(|root| root.join("hooks").is_dir())
}

/// Whether `record_root` has nothing to write: there is no plugin folder (a standalone CLI), or the record holds its
/// path already. `false` also when this port cannot tell (a path Python would spell another way).
pub(super) fn is_current(env: &Env) -> bool {
    let state = config::state_dir(env);
    let Some(root) = plugin_root(env, state.as_ref()) else {
        return true;
    };
    let (Some(state), true) = (state, prints_as_written(&root)) else {
        return false;
    };
    root.to_str().is_some_and(|text| {
        std::fs::read(state.join(RECORD_NAME)).is_ok_and(|held| held == text.as_bytes())
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::is_current;
    use mem_core::config::Env;
    use std::path::Path;

    fn machine(record: Option<&str>) -> (tempfile::TempDir, String, Env) {
        let dir = tempfile::tempdir().expect("temp dir");
        let plugin = dir.path().join("plugin");
        std::fs::create_dir_all(plugin.join("hooks")).expect("hooks folder");
        let state = dir.path().join("state");
        std::fs::create_dir_all(&state).expect("state folder");
        if let Some(text) = record {
            std::fs::write(state.join("plugin-root"), text).expect("record");
        }
        let plugin = plugin.to_str().expect("utf-8").to_owned();
        let env = Env::from_pairs([
            ("MEM_DATA", state.to_str().expect("utf-8")),
            ("MEM_PLUGIN_ROOT", plugin.as_str()),
        ]);
        (dir, plugin, env)
    }

    #[test]
    fn nothing_is_due_without_a_plugin_folder_or_when_the_record_holds_it() {
        let (_dir, _plugin, mut env) = machine(None);
        assert!(!is_current(&env), "no record yet: Python writes it");
        env.set("MEM_PLUGIN_ROOT", "/no/such/plugin");
        assert!(is_current(&env), "no folder with hooks/: nothing to record");
        let (_dir, plugin, env) = machine(Some("placeholder"));
        assert!(!is_current(&env));
        let state = Path::new(env.get("MEM_DATA").expect("data")).join("plugin-root");
        std::fs::write(state, &plugin).expect("record");
        assert!(is_current(&env));
    }
}
