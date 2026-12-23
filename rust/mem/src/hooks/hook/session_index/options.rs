//! What the bash `session-index.sh` exported before it ran `mem session-index --hook`, which `handle` of
//! `hooks/session_index.py` adds to its own environment (`export_options`): the store, `loaded_rules`, `rules_layout`.
//! (The Codex options are already in `env`: `hook/codex.rs`.)

use super::super::paths;
use mem_core::config::Env;

const OPTION_STORE: &str = "CLAUDE_PLUGIN_OPTION_STORE";
const OPTION_MEMORIES: &str = "CLAUDE_PLUGIN_OPTION_MEMORIES";
const LOADED_RULES: &str = "CLAUDE_PLUGIN_OPTION_LOADED_RULES";
const RULES_LAYOUT: &str = "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT";
const RULES_LAYOUTS: [&str; 2] = ["grouped", "digest"];
pub(super) const AUTO_CAPTURE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE";
pub(super) const RUNNER: &str = "CLAUDE_PLUGIN_OPTION_RUNNER";

/// `store_env.store_env` and the rest of `export_options`: `env` with what the hook exports added.
pub(super) fn exported(env: &Env) -> Env {
    let mut out = env.clone();
    let store = env
        .get(OPTION_STORE)
        .map(str::to_owned)
        .or_else(|| Some(paths::configured_store(env)).filter(|s| !s.is_empty()))
        .or_else(|| paths::default_store(env));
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
