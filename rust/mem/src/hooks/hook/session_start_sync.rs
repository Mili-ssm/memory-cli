//! `mem hook session-start-sync`: the port of `hooks/session_start_sync.py`. Silent, always exit 0, and it never reads
//! standard input (`NO_INPUT`). With a store configured it starts `mem history commit --hook --detached --point
//! start` detached with its input closed; without one (or in the sandbox, as Python) nothing starts.
//!
//! The store is the one `store_env.store_env` exports: the option, else the first line of the `store` config file,
//! else the marked default store (spelled as `Path` does, `paths`); a store already in `MEM_STORE` also counts. Where
//! neither a `mem` binary nor the interpreter is known, the call goes to Python before anything starts (`run` returns
//! why).

use super::{detached, paths};
use mem_core::config::Env;
use mem_core::platform::sandbox;

const OPTION_STORE: &str = "CLAUDE_PLUGIN_OPTION_STORE";
const OPTION_MEMORIES: &str = "CLAUDE_PLUGIN_OPTION_MEMORIES";
const COMMAND: [&str; 6] = [
    "history",
    "commit",
    "--hook",
    "--detached",
    "--point",
    "start",
];

/// Why a hook that starts something hands over.
pub(super) const NO_PROGRAM: &str = "neither a native binary nor an interpreter to start";

/// `env` with `MEM_STORE` / `MEM_MEMORIES` as `store_env.store_env` exports them.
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
    out
}

/// Runs the handler; an error is why Python must (nothing was started or written).
pub(super) fn run(env: &Env) -> Result<(), &'static str> {
    if sandbox::active(env) {
        return Ok(());
    }
    let exported = exported(env);
    if exported.get_exact("MEM_STORE").is_none_or(str::is_empty) {
        return Ok(());
    }
    let target = detached::target(&exported, None).ok_or(NO_PROGRAM)?;
    detached::start(&exported, &target, &COMMAND, None, &[]);
    Ok(())
}
