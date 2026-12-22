//! `mem hook session-start-sync`: the port of `hooks/session_start_sync.py`. Silent, always exit 0, and it never reads
//! standard input (`NO_INPUT`). With a store configured it starts `mem history commit --hook --detached --point
//! start` detached with its input closed; without one (or in the sandbox, as Python) nothing starts.
//!
//! The store is the one `store_env.store_env` exports: the option, else the first line of the `store` config file,
//! else the marked default store; a store already in `MEM_STORE` also counts. Python spells the default store with
//! `Path`: where that differs from the text here, and where neither a `mem` binary nor the interpreter is known,
//! the call goes to Python before anything starts (`run` returns why).

use super::detached;
use mem_core::config::{self, Env};
use mem_core::platform::{WINDOWS, sandbox};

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
pub(super) const UNKNOWN_STORE: &str = "a store this port does not know";
pub(super) const NO_PROGRAM: &str = "neither a native binary nor an interpreter to start";

/// `env` with `MEM_STORE` / `MEM_MEMORIES` as `store_env.store_env` exports them; `None` when Python would spell the
/// default store in a way this port does not.
pub(super) fn exported(env: &Env) -> Option<Env> {
    let mut out = env.clone();
    let from_option = env
        .get_exact(OPTION_STORE)
        .filter(|store| !store.is_empty());
    let configured = config::config_store(WINDOWS, env);
    let store = if let Some(store) = from_option {
        Some(store.to_owned())
    } else if !configured.is_empty() {
        Some(configured)
    } else {
        match config::default_store_for(WINDOWS, env) {
            Some(path) => Some(
                path.to_str()
                    .filter(|_| super::session_env::prints_as_written(&path))?
                    .to_owned(),
            ),
            None => None,
        }
    };
    if let Some(store) = store {
        out.set("MEM_STORE", &store);
    }
    if let Some(memories) = env.get_exact(OPTION_MEMORIES).filter(|m| !m.is_empty()) {
        out.set("MEM_MEMORIES", memories);
    }
    Some(out)
}

/// Runs the handler; an error is why Python must (nothing was started or written).
pub(super) fn run(env: &Env) -> Result<(), &'static str> {
    if sandbox::active(env) {
        return Ok(());
    }
    let exported = exported(env).ok_or(UNKNOWN_STORE)?;
    if exported.get_exact("MEM_STORE").is_none_or(str::is_empty) {
        return Ok(());
    }
    let target = detached::target(&exported, None).ok_or(NO_PROGRAM)?;
    detached::start(&exported, &target, &COMMAND, None, &[]);
    Ok(())
}
