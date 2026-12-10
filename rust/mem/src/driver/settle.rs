//! `mem-settle run`, `status` and `ack` (`entry/settle.py`): one bounded settling run in the background.
//!
//! Everything is decided before the first side effect (the lock, the state folder): [`answer`] returns `None` (a
//! deferral that has created nothing) for what Python alone answers. Native: `run`, `status`, `ack` with the
//! options of [`cli`], the `claude` runner, a protocol Python accepts, an installation the binary can read. Left to
//! Python: `--dry-run`, `--self-check`, every other argv form, the `codex` runner or a runner value that is not
//! valid (Python writes a `failed` status for it), `MEM_IMPL=python`, a clock pin, a state it cannot read as Python
//! does.

mod child;
mod cli;
mod plan;
mod run;
mod status;
mod verdicts;

use crate::protocol;
use cli::Command;
use mem_core::config::Env;
use mem_core::platform::text_mode;
use plan::Store;
use std::ffi::OsString;

/// `entry/settle.py::main` for the argv `args`: the exit code, or `None` when Python must answer.
#[must_use]
pub fn answer(args: &[OsString], env: &Env) -> Option<i32> {
    if env.get_exact("MEM_IMPL") == Some("python") || !protocol::accepted(env) || clock_pinned(env)
    {
        return None;
    }
    let (command, given) = cli::parse(args)?;
    let store = match plan::store_of(&given, env)? {
        Store::Found(path) => path,
        Store::Missing(shown) => return Some(no_store(command, shown.as_deref())),
    };
    match command {
        Command::Status => status::show(&store, env),
        Command::Ack => status::ack(&store, env),
        Command::Run => Some(run::start(&plan::run_plan(&store, &given, env)?)),
    }
}

/// A clock pin of the test suite (`MEM_TEST_CLOCK=1` with a `MEM_TODAY`): Python validates it at start.
fn clock_pinned(env: &Env) -> bool {
    env.get("MEM_TEST_CLOCK") == Some("1") && env.get("MEM_TODAY").is_some()
}

/// `_no_store`: `run` is silent and exits 0 (it starts from a hook); the others tell it on stderr and exit 2.
fn no_store(command: Command, shown: Option<&str>) -> i32 {
    if command == Command::Run {
        return 0;
    }
    text_mode::write_stderr(&format!(
        "mem-settle: no store at {}\n",
        shown.unwrap_or("None")
    ));
    2
}
