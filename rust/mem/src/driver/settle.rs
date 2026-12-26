//! `mem-settle run`, `status` and `ack` (`entry/settle.py`): one bounded settling run in the background.
//!
//! Everything is decided before the first side effect (the lock, the state folder): [`answer`] returns `None` (a
//! deferral that has created nothing) for what Python alone answers. Native: `run`, `status`, `ack` with the
//! options of [`cli`], the `claude` and `codex` runners (a runner value that is no runner is a `failed` status, as Python writes it), `--dry-run`, `--self-check` (the checks of `entry/settle.py::self_check` made on this binary's own code, in a temporary folder), a protocol Python accepts, and the installation: the brief is embedded in the binary; the folder of `memory_cli`
//! for the `mem` calls' `PYTHONPATH` is read off `mem-py` when one sits beside the binary, and left out when there is none
//! or it cannot be read (the self-check still hands over then). Left to
//! Python: every other argv form, `MEM_IMPL=python`, a state it cannot read as Python does. A clock pin that is
//! not a day or a refused protocol is answered natively by the shared preflight ([`protocol::preflight`], exit 2 or 78),
//! before anything is created; a valid pin changes nothing here (`entry/settle.py` never reads the day, and the `mem`
//! it starts reads the pin itself).

mod cli;
mod dry_run;
mod plan;
mod run;
mod self_check;
mod status;
mod verdicts;

use crate::protocol::{self, Preflight};
use cli::{Command, Parsed};
use mem_core::config::Env;
use mem_core::platform::text_mode;
use plan::Store;
use std::ffi::OsString;

/// `entry/settle.py::main` for the argv `args`: the exit code, or `None` when Python must answer.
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
    match cli::parse(args)? {
        Parsed::SelfCheck => self_check::answer(env, crate::driver::env::process_vars()?),
        Parsed::Refused(why) => {
            text_mode::write_stderr(&format!("mem-settle: error: {why}\n"));
            Some(2)
        }
        Parsed::Command(command, given) => on_store(command, &given, env),
    }
}

/// `status`, `ack` or `run` on the store the call names.
fn on_store(command: Command, given: &cli::Args, env: &Env) -> Option<i32> {
    let store = match plan::store_of(given, env)? {
        Store::Found(path) => path,
        Store::Missing(shown) => return Some(no_store(command, shown.as_deref())),
    };
    match command {
        Command::Status => status::show(&store, env),
        Command::Ack => status::ack(&store, env),
        Command::Run if given.dry_run => dry_run::show(&plan::run_plan(&store, given, env, true)?),
        Command::Run => {
            let plan = plan::run_plan(&store, given, env, false)?;
            mem_core::platform::interrupt::install();
            Some(run::start(&plan))
        }
    }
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
