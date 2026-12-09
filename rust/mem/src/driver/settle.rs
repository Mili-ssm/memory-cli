//! `mem-settle status` and `ack` (`entry/settle.py`): one bounded settling run in the background.
//!
//! Everything is decided before the first side effect (the lock, the state folder): [`answer`] returns `None` (a
//! deferral that has created nothing) for what Python alone answers. Native: `status` and `ack` with the options
//! of [`cli`] and a protocol Python accepts. Left to Python: `run` (it ships later with its own parity world),
//! `--dry-run`, `--self-check`, every other argv form, `MEM_IMPL=python`, a clock pin, a state it cannot read as
//! Python does.

//! `mem-settle run`, `status` and `ack` (`entry/settle.py`): one bounded settling run in the background.
//!
//! Everything is decided before the first side effect (the lock, the state folder): [`answer`] returns `None` (a
//! deferral that has created nothing) for what Python alone answers. Native: `run`, `status`, `ack` with the
//! options of [`cli`], the `claude` runner, a protocol Python accepts, an installation the binary can read. Left to
//! Python: `--dry-run`, `--self-check`, every other argv form, the `codex` runner or a runner value that is not
//! valid (Python writes a `failed` status for it), `MEM_IMPL=python`, a clock pin, a state it cannot read as Python
//! does.

mod cli;
mod plan;
mod status;

use crate::protocol;
use cli::Command;
use mem_core::config::Env;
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
    if command == Command::Run {
        return None;
    }
    let store = match plan::store_of(&given, env)? {
        Store::Found(path) => path,
        Store::Missing(shown) => return Some(no_store(shown.as_deref())),
    };
    match command {
        Command::Status => status::show(&store, env),
        Command::Ack => status::ack(&store, env),
        Command::Run => None,
    }
}

/// A clock pin of the test suite (`MEM_TEST_CLOCK=1` with a `MEM_TODAY`): Python validates it at start.
fn clock_pinned(env: &Env) -> bool {
    env.get("MEM_TEST_CLOCK") == Some("1") && env.get("MEM_TODAY").is_some()
}

/// `_no_store`: told on stderr, exit 2.
fn no_store(shown: Option<&str>) -> i32 {
    eprintln!("mem-settle: no store at {}", shown.unwrap_or("None"));
    2
}
