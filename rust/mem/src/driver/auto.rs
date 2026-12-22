//! `mem-auto` (`entry/auto.py`, `core/auto_state.py`): one bounded curation run, started by the `SessionEnd` hook when
//! the plugin option `auto_curation` is exactly `true`. The contract of the budget, the retry marks and the hold is
//! the module docstring of `memory_cli/entry/auto.py`. The status file is shared with Python: either version goes on
//! from what the other wrote.
//!
//! `auto` is the one driver that uses others: its phases run [`synthesize`](crate::driver::synthesize),
//! [`integrate`](crate::driver::integrate) and [`split`](crate::driver::split) in this process, under the one run lock.
//!
//! A real run installs the interrupt handlers before anything else: after an interrupt no further phase, session or
//! `mem` call starts, the status stays `running` (Python's `KeyboardInterrupt` passes its `except Exception` too), the
//! lock is released and the exit code is 128 plus the signal.

mod cli;
mod commands;
mod phases;
mod run;
mod self_check;
mod state;

use crate::driver::{EXIT_USAGE, refuse};
use crate::protocol::{self, Preflight};
use cli::{Command, Parsed};
use mem_core::config::{Env, STORE_MARKER};
use mem_core::files::is_file;
use std::ffi::OsString;

const NAME: &str = "mem-auto";

/// `entry/auto.py::main` for the argv `args`: the exit code, or `None` when Python must answer.
#[must_use]
pub fn answer(args: &[OsString], env: &Env) -> Option<i32> {
    if env.get_exact("MEM_IMPL") == Some("python") {
        return None;
    }
    match protocol::preflight(env) {
        Preflight::Go => {}
        Preflight::Refused(refusal) => return Some(refusal.print()),
        Preflight::Defer(_) => return None,
    }
    let given = match cli::parse(args) {
        Parsed::Run(given) => given,
        Parsed::Exit(code) => return Some(code),
    };
    if given.self_check {
        return Some(self_check::answer(env));
    }
    let Some(command) = given.command else {
        return Some(refuse(NAME, "error: a command is required"));
    };
    if command == Command::Run
        && let Some(code) = crate::driver::codex::refuse_codex(
            "mem-auto (the curator)",
            given.runner.as_deref(),
            env,
        )
    {
        return Some(code); // before the store check: a run that starts from a hook is silent otherwise
    }
    let store = crate::driver::env::resolve_store(given.store.as_deref(), env);
    let store = match store {
        Some(store) if is_file(&store.join(STORE_MARKER)) => store,
        _ if command == Command::Run => return Some(0), // silent: it starts from a hook
        other => {
            let shown =
                other.map_or_else(|| "None".to_owned(), |s| s.to_string_lossy().into_owned());
            mem_core::platform::text_mode::write_stderr(&format!("{NAME}: no store at {shown}\n"));
            return Some(EXIT_USAGE);
        }
    };
    Some(match command {
        Command::Run => run::command(&store, env, &given),
        Command::Due => commands::due(&store, env, given.threshold.as_deref()),
        Command::Status => commands::status(&store, env),
        Command::Ack => commands::ack(&store, env),
    })
}
