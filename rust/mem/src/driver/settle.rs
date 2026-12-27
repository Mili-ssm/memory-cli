//! `mem-settle run`, `status` and `ack` (`entry/settle.py`): one bounded settling run in the background.
//!
//! Everything is decided before the first side effect (the lock, the state folder): [`answer`] returns `None` (a
//! deferral that has created nothing) for what Python alone answers. Native: `run`, `status`, `ack` with the
//! options of [`cli`], the `claude` and `codex` runners (a runner value that is no runner is a `failed` status, as Python writes it), `--dry-run`, `--self-check` (`driver::self_check`), a protocol Python accepts, and the installation: the brief is embedded in the binary; the folder of `memory_cli`
//! for the `mem` calls' `PYTHONPATH` is read off `mem-py` when one sits beside the binary, and left out when there is none
//! or it cannot be read. Left to
//! Python: every other argv form, `MEM_IMPL=python`, a state it cannot read as Python does. A clock pin that is
//! not a day or a refused protocol is answered natively by the shared preflight ([`protocol::preflight`], exit 2 or 78),
//! before anything is created; a valid pin changes nothing here (`entry/settle.py` never reads the day, and the `mem`
//! it starts reads the pin itself).

mod cli;
mod dry_run;
mod plan;
mod run;
mod status;
mod verdicts;

use crate::protocol::{self, Preflight};
use cli::{Command, Parsed};
use mem_core::config::Env;
use mem_core::platform::text_mode;
use plan::Store;
const NAME: &str = "mem-settle";
use std::ffi::OsString;

/// `entry/settle.py::main` for the argv `args`: the exit code, or `None` when Python must answer.
#[must_use]
pub fn answer(args: &[OsString], env: &Env) -> i32 {
    match protocol::preflight(env) {
        Preflight::Go => {}
        Preflight::Refused(refusal) => return refusal.print(),
    }
    match cli::parse(args) {
        Parsed::Help => {
            text_mode::write_stdout(cli::HELP);
            0
        }
        Parsed::SelfCheck => crate::driver::self_check::command(env),
        Parsed::Refused(why) => {
            text_mode::write_stderr(&format!(
                "mem-settle: error: {why}
"
            ));
            2
        }
        Parsed::Command(command, given) => on_store(command, &given, env),
    }
}

/// `status`, `ack` or `run` on the store the call names.
fn on_store(command: Command, given: &cli::Args, env: &Env) -> i32 {
    let Some(found) = plan::store_of(given, env) else {
        return crate::driver::refuse(NAME, "the store path cannot be resolved: give a full path");
    };
    let store = match found {
        Store::Found(path) => path,
        Store::Missing(shown) => return no_store(command, shown.as_deref()),
    };
    let answered = match command {
        Command::Status => status::show(&store, env),
        Command::Ack => status::ack(&store, env),
        Command::Run if given.dry_run => {
            plan::run_plan(&store, given, env, true).and_then(|plan| dry_run::show(&plan))
        }
        Command::Run => plan::run_plan(&store, given, env, false).map(|plan| {
            mem_core::platform::interrupt::install();
            run::start(&plan)
        }),
    };
    answered.unwrap_or_else(|| {
        let folder = plan::state_of(&store, env).map_or_else(
            || "the state folder".to_owned(),
            |dir| dir.display().to_string(),
        );
        // a run that cannot be made is a failure, not a usage error
        text_mode::write_stderr(&format!(
            "mem-settle: cannot use {folder}: check status.json, the runs folder and their permissions
"
        ));
        1
    })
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
