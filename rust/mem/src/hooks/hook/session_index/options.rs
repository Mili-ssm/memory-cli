//! What the bash `session-index.sh` exported before it ran `mem session-index --hook`, which `handle` of
//! `hooks/session_index.py` adds to its own environment (`export_options`): the store, `loaded_rules`, `rules_layout`.
//! (The Codex options are not ported: a Codex call goes to Python.)

use super::super::session_env::prints_as_written;
use mem_core::config::{self, Env};
use mem_core::platform::WINDOWS;

const OPTION_STORE: &str = "CLAUDE_PLUGIN_OPTION_STORE";
const OPTION_MEMORIES: &str = "CLAUDE_PLUGIN_OPTION_MEMORIES";
const LOADED_RULES: &str = "CLAUDE_PLUGIN_OPTION_LOADED_RULES";
const RULES_LAYOUT: &str = "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT";
const RULES_LAYOUTS: [&str; 2] = ["grouped", "digest"];
pub(super) const AUTO_CAPTURE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE";
pub(super) const RUNNER: &str = "CLAUDE_PLUGIN_OPTION_RUNNER";

/// Whether the store would come from the marked default store, which Python spells with `Path` where this port
/// cannot reproduce it (`//`, a trailing slash); decided from the environment before standard input is read.
pub(super) fn store_spelled_by_python(env: &Env) -> bool {
    env.get(OPTION_STORE).is_none()
        && config::config_store(WINDOWS, env).is_empty()
        && config::default_store_for(WINDOWS, env).is_some_and(|path| !prints_as_written(&path))
}

/// `store_env.store_env` and the rest of `export_options`: `env` with what the hook exports added.
pub(super) fn exported(env: &Env) -> Env {
    let mut out = env.clone();
    let store = env
        .get(OPTION_STORE)
        .map(str::to_owned)
        .or_else(|| Some(config::config_store(WINDOWS, env)).filter(|s| !s.is_empty()))
        .or_else(|| {
            config::default_store_for(WINDOWS, env)
                .and_then(|path| path.to_str().map(str::to_owned))
        });
    if let Some(store) = store {
        out.set("MEM_STORE", &store);
    }
    if let Some(memories) = env.get(OPTION_MEMORIES) {
        out.set("MEM_MEMORIES", memories);
    }
    if env.get_exact(LOADED_RULES) == Some("false") {
        out.set("MEM_LOADED_RULES", "off");
    }
    if let Some(layout) = env
        .get_exact(RULES_LAYOUT)
        .filter(|l| RULES_LAYOUTS.contains(l))
    {
        out.set("MEM_RULES_LAYOUT", layout);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::exported;
    use mem_core::config::Env;

    fn env(pairs: &[(&str, &str)]) -> Env {
        Env::from_pairs(pairs.iter().copied())
    }

    #[test]
    fn the_options_become_the_variables_the_engine_reads() {
        let out = exported(&env(&[
            ("CLAUDE_PLUGIN_OPTION_STORE", "/s"),
            ("CLAUDE_PLUGIN_OPTION_MEMORIES", "/m"),
            ("CLAUDE_PLUGIN_OPTION_LOADED_RULES", "false"),
            ("CLAUDE_PLUGIN_OPTION_RULES_LAYOUT", "digest"),
        ]));
        for (name, value) in [
            ("MEM_STORE", "/s"),
            ("MEM_MEMORIES", "/m"),
            ("MEM_LOADED_RULES", "off"),
            ("MEM_RULES_LAYOUT", "digest"),
        ] {
            assert_eq!(out.get_exact(name), Some(value), "{name}");
        }
    }

    #[test]
    fn what_is_not_set_or_not_valid_exports_nothing() {
        let out = exported(&env(&[
            ("HOME", "/nonexistent-home"),
            ("CLAUDE_PLUGIN_OPTION_LOADED_RULES", "true"),
            ("CLAUDE_PLUGIN_OPTION_RULES_LAYOUT", "flat"),
            ("CLAUDE_PLUGIN_OPTION_MEMORIES", ""),
        ]));
        for name in [
            "MEM_STORE",
            "MEM_MEMORIES",
            "MEM_LOADED_RULES",
            "MEM_RULES_LAYOUT",
        ] {
            assert_eq!(out.get_exact(name), None, "{name}");
        }
    }
}
