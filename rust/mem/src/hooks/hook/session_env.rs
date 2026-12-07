//! `mem hook session-env`: the port of `hooks/session_env.py`. It hands the plugin options to the session's shell
//! commands by appending exports to `CLAUDE_ENV_FILE` (`env_file`) and to the config files `mem` falls back on
//! (`option_file`), then exports the runner, the `claude` binary, the research depth and the rules layout.
//!
//! It never reads standard input (`NO_INPUT` in `hooks/registry.py`), prints nothing and always exits 0. Every file
//! it writes is written in Python's order, one write at a time, and a failed write is ignored as there.
//!
//! Handed over to Python, decided before the first write: `auto_settle` on (`settles`: its `settle log` child is
//! not ported) and, in `needs_python`, a default store to make with `mem init` (a store option or config file may still name another
//! store, which only the order of the writes tells, so any missing marker defers), a default store folder Python
//! would print in another spelling than `PathBuf` does, and a current folder that is gone (Python's
//! `Path.cwd()` fails there and the hook prints its error). On Windows every call is handed over.

mod env_file;
mod option_file;

use mem_core::config::{self, Env};
use mem_core::platform::{WINDOWS, executables};
use std::path::Path;

const OPTION_STORE: &str = "CLAUDE_PLUGIN_OPTION_STORE";
const OPTION_MEMORIES: &str = "CLAUDE_PLUGIN_OPTION_MEMORIES";
const OPTION_RUNNER: &str = "CLAUDE_PLUGIN_OPTION_RUNNER";
const OPTION_AUTO_SETTLE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE";
const OPTION_RULES_LAYOUT: &str = "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT";
const OPTION_RESEARCH_DEPTH: &str = "CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH";
const DEPTHS: [&str; 3] = ["memory", "contrast", "deep"];
const RULES_LAYOUTS: [&str; 2] = ["grouped", "digest"];

/// Whether the option `auto_settle` is exactly `true`: Python then runs `settle log` after the exports.
pub(super) fn settles(env: &Env) -> bool {
    env.get_exact(OPTION_AUTO_SETTLE) == Some("true")
}

/// Whether the rest of the module text sends the call to Python. Reads the file system, writes nothing.
pub(super) fn needs_python(env: &Env) -> bool {
    needs_python_on(WINDOWS, env)
}

/// Windows always goes to Python: the parity suite skips there (Python spells the default store with
/// `WindowsPath`), so no run would check a native answer.
fn needs_python_on(windows: bool, env: &Env) -> bool {
    windows || default_store_unservable(env) || std::env::current_dir().is_err()
}

/// No store option and a default store that is missing (`mem init` runs) or that Python prints differently.
fn default_store_unservable(env: &Env) -> bool {
    if !env.get_exact(OPTION_STORE).unwrap_or_default().is_empty() {
        return false;
    }
    let Some(path) = config::default_store_path_for(WINDOWS, env) else {
        return false; // no data folder: Python makes no store either
    };
    !path.join(config::STORE_MARKER).is_file() || !prints_as_written(&path)
}

/// Whether `str(Path(text))` of Python spells `path` as it is: no empty or `.` component after the first (`a//b`,
/// `a/./b`, a trailing slash), no leading `.`, and no Windows separator rules.
pub(super) fn prints_as_written(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    let mut parts = text.split('/');
    let first = parts.next().unwrap_or_default();
    !WINDOWS && first != "." && parts.all(|part| !part.is_empty() && part != ".")
}

/// Runs the handler: the writes of `handle` in `session_env.py`, in its order.
pub(super) fn run(env: &Env) {
    let option_store = env.get_exact(OPTION_STORE).unwrap_or_default();
    export_store(env, option_store);
    sync(
        env,
        "memories",
        env.get_exact(OPTION_MEMORIES).unwrap_or_default(),
        "MEM_MEMORIES",
    );
    export_choices(env, &executables::find_claude(env.vars()));
}

/// `option_file::sync`, then the export of a set option (even when a hand-written file was kept).
fn sync(env: &Env, name: &str, value: &str, variable: &str) {
    option_file::sync(env, name, value);
    if !value.is_empty() {
        env_file::export(env, variable, value);
    }
}

fn export_store(env: &Env, option_store: &str) {
    sync(env, "store", option_store, "MEM_STORE");
    if !option_store.is_empty() {
        return;
    }
    // a `store` config file that names a store is `mem`'s to resolve: no default store is exported over it
    let configured = config::config_store(WINDOWS, env);
    let named = if configured.is_empty() {
        config::default_store_for(WINDOWS, env)
            .and_then(|path| path.to_str().map(str::to_owned))
            .unwrap_or_default()
    } else {
        configured
    };
    if !named.is_empty() {
        env_file::export(env, "MEM_STORE", &named);
    }
}

/// The runner, the `claude` binary, the research depth and the rules layout. The runner is `MEM_RUNNER_OPTION`,
/// never `MEM_RUNNER`: the `runner` config file and `--runner` must outrank it.
fn export_choices(env: &Env, claude: &str) {
    if let Some(runner) = env.get(OPTION_RUNNER) {
        env_file::export(env, "MEM_RUNNER_OPTION", runner);
    }
    if !claude.is_empty() {
        env_file::export(env, "MEM_CLAUDE", claude);
    }
    if let Some(depth) = env
        .get_exact(OPTION_RESEARCH_DEPTH)
        .filter(|d| DEPTHS.contains(d))
    {
        env_file::export(env, "MEM_RESEARCH_DEPTH", depth);
    }
    if let Some(layout) = env
        .get_exact(OPTION_RULES_LAYOUT)
        .filter(|l| RULES_LAYOUTS.contains(l))
    {
        env_file::export(env, "MEM_RULES_LAYOUT", layout);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_hands_every_call_to_python() {
        let env = Env::from_pairs([(OPTION_STORE, "/s")]);
        assert!(needs_python_on(true, &env));
        assert!(!needs_python_on(false, &env));
    }

    #[test]
    fn a_path_python_would_respell_is_not_served() {
        for (text, ok) in [
            ("/a/b/agent-memory/store", true),
            ("rel/store", true),
            ("/a//b", false),
            ("/a/./b", false),
            ("/a/b/", false),
            ("./a", false),
            ("//a", false),
        ] {
            assert_eq!(
                prints_as_written(Path::new(text)),
                cfg!(not(windows)) && ok,
                "{text}"
            );
        }
    }
}
