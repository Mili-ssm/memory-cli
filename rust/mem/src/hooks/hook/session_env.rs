//! `mem hook session-env`: the port of `hooks/session_env.py`. It hands the plugin options to the session's shell
//! commands by appending exports to `CLAUDE_ENV_FILE` (`env_file`) and to the config files `mem` falls back on
//! (`option_file`), then exports the runner, the `claude` binary, the research depth and the rules layout.
//!
//! It never reads standard input (`NO_INPUT` in `hooks/registry.py`), prints nothing and always exits 0. Every file
//! it writes is written in Python's order, one write at a time, and a failed write is ignored as there. With no store
//! named, a missing default store is made by a `mem init` child bounded to `INIT_LIMIT`; with `auto_settle` on, a
//! bounded `mem settle log` child follows the exports. Without a program to start either, the step is skipped. An
//! option whose variable is not text is ignored, with a line on stderr.

mod env_file;
mod option_file;

use super::{detached, paths, paths::Store};
use mem_core::config::{self, Env};
use mem_core::platform::{WINDOWS, executables, text_mode};
use std::time::{Duration, Instant};

const OPTION_STORE: &str = "CLAUDE_PLUGIN_OPTION_STORE";
const OPTION_MEMORIES: &str = "CLAUDE_PLUGIN_OPTION_MEMORIES";
const OPTION_RUNNER: &str = "CLAUDE_PLUGIN_OPTION_RUNNER";
const OPTION_AUTO_SETTLE: &str = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE";
const OPTION_SETTLE_MINUTES: &str = "CLAUDE_PLUGIN_OPTION_AUTO_SETTLE_MINUTES";
const OPTION_RULES_LAYOUT: &str = "CLAUDE_PLUGIN_OPTION_RULES_LAYOUT";
const OPTION_RESEARCH_DEPTH: &str = "CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH";
const DEPTHS: [&str; 3] = ["memory", "contrast", "deep"];
const RULES_LAYOUTS: [&str; 2] = ["grouped", "digest"];
const INIT_LIMIT: Duration = Duration::from_secs(3);
/// Whole seconds of the hook's 5 s time-out that init and settle log share.
const BUDGET: u64 = 4;
const SETTLE_LIMIT: u64 = 2;

/// Runs the handler: the writes of `handle` in `session_env.py`, in its order. `started` is when the hook began.
pub(super) fn run(env: &Env, started: Instant) {
    export_store(env);
    sync(env, "memories", OPTION_MEMORIES, "MEM_MEMORIES");
    let claude = executables::find_claude(env.vars());
    export_choices(env, &claude);
    if env.get_exact(OPTION_AUTO_SETTLE) == Some("true") {
        settle(env, started, &claude);
    }
}

/// `option_file::sync`, then the export of a set option (even when a hand-written file was kept). A value that is not
/// text leaves the files as they are: it is not the cleared option that removes them.
fn sync(env: &Env, name: &str, option: &str, variable: &str) {
    if env.is_unreadable(option) {
        text_mode::write_stderr(&format!(
            "memory: hook: session-env: {option} is not text, so it was ignored\n"
        ));
        return;
    }
    let value = env.get_exact(option).unwrap_or_default();
    option_file::sync(env, name, value);
    if !value.is_empty() {
        env_file::export(env, variable, value);
    }
}

fn export_store(env: &Env) {
    if let Err(variable) = paths::hook_store(env) {
        paths::say_no_store("session-env", variable);
        return;
    }
    sync(env, "store", OPTION_STORE, "MEM_STORE");
    // asked again: the sync removes the config file a cleared option had written. A `store` config file that names a
    // store is `mem`'s to resolve: no default store is exported over it
    let named = match paths::hook_store(env) {
        Ok(Store::Configured(path)) => Some(path),
        Ok(Store::Default(_)) => made_default_store(env),
        Ok(Store::Option(_)) | Err(_) => None,
    };
    if let Some(named) = named {
        env_file::export(env, "MEM_STORE", &named);
    }
}

/// The default store, made first when its marker is missing (an init cut short is finished at the next start).
fn made_default_store(env: &Env) -> Option<String> {
    // no data folder: `mem init` could only fail
    config::default_store_path_for(WINDOWS, env)?;
    if paths::default_store(env).is_none()
        && let Some(target) = detached::target(env, None)
    {
        detached::run_bounded(env, &target, &["init"], &[], INIT_LIMIT);
    }
    paths::default_store(env)
}

/// Background settling (option `auto_settle`, exactly `true`): the variables that let the write path of this
/// session's shell commands start a settling run, then `settle log`, which creates the settle state and records the
/// memories that exist as judged.
fn settle(env: &Env, started: Instant, claude: &str) {
    env_file::export(env, "MEM_SETTLE_AUTO", "1");
    let minutes = env.get(OPTION_SETTLE_MINUTES).unwrap_or("30");
    env_file::export(env, "MEM_SETTLE_MINUTES", minutes);
    if !claude.is_empty() {
        env_file::export(env, "MEM_SETTLE_CLAUDE", claude);
    }
    let store = paths::hook_store(env).ok().and_then(Store::path);
    let left = BUDGET.saturating_sub(started.elapsed().as_secs()); // whole seconds, as bash `SECONDS`
    if let Some(store) = store
        && left >= 1
        && let Some(target) = detached::target(env, None)
    {
        let memories = env.get_exact(OPTION_MEMORIES).unwrap_or_default();
        detached::run_bounded(
            env,
            &target,
            &["settle", "log"],
            &[("MEM_STORE", &store), ("MEM_MEMORIES", memories)],
            Duration::from_secs(left.min(SETTLE_LIMIT)),
        );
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
