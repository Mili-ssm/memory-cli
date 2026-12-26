//! The plugin-root record (`commands/install.py::record_root`): `<state dir>/plugin-root` names the plugin folder
//! for a launcher. Written only when it differs, with private modes, never through a link; a failure is ignored.

use super::super::paths;
use mem_core::config::{self, Env};
use mem_core::platform::files::private_dir;
use mem_core::platform::safe_io;

const RECORD_NAME: &str = "plugin-root";

/// Writes the record of the plugin folder `env` names; nothing without one (a standalone CLI).
pub(in crate::hooks) fn write(env: &Env) {
    let (Some(root), Some(state)) = (config::plugin_root(env), config::state_dir(env)) else {
        return;
    };
    let target = state.join(RECORD_NAME);
    let data = paths::spelled(&root);
    if safe_io::refuse_symlink_chain(&state, &target).is_err()
        || std::fs::read(&target).is_ok_and(|held| held == data.as_bytes())
    {
        return;
    }
    let _ = private_dir(&state)
        .and_then(|()| safe_io::replace_file(&target, data.as_bytes(), Some(0o600)));
}

#[cfg(test)]
mod tests {
    use super::write;
    use mem_core::config::Env;

    #[test]
    fn the_record_holds_the_plugin_folder_and_nothing_is_made_without_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let plugin = dir.path().join("plugin");
        std::fs::create_dir_all(plugin.join("hooks")).expect("hooks folder");
        let state = dir.path().join("state");
        let text = |path: &std::path::Path| path.to_str().expect("utf-8").to_owned();
        let mut env = Env::from_pairs([("MEM_DATA", text(&state).as_str())]);
        env.set("MEM_PLUGIN_ROOT", &text(&dir.path().join("none")));
        write(&env);
        assert!(!state.exists());
        env.set("MEM_PLUGIN_ROOT", &text(&plugin));
        write(&env);
        let held = std::fs::read_to_string(state.join("plugin-root")).expect("record");
        assert_eq!(held, text(&plugin));
    }
}
