//! `mem-capture run` (`entry/capture.py`, `capture/window.py`): read one window of a transcript with one headless
//! session and keep the validated candidates in a local file; `--write` applies them to the project's memory
//! ([`apply`]). The extract, the checks and the `mem` command lines are `mem_core::capture`.
//!
//! `auto`, `sweep`, `exclude` and `ack` are not ported: they are refused with exit 2.
//!
//! Left to Python, before anything is written: `MEM_IMPL=python`, an environment variable that is no text, and a
//! project or a store whose memories this port cannot read as Python does.
//!
//! The run installs the interrupt handlers: the session and the `mem` call in progress stop, the work folder is
//! removed, no result is written and the exit code is 128 plus the signal.

mod apply;
mod cli;
mod window;

use crate::driver::refuse;
use crate::protocol::{self, Preflight};
use cli::Parsed;
use mem_core::config::Env;
use std::ffi::OsString;

const NAME: &str = "mem-capture";

/// `entry/capture.py::main` for the argv `args`: the exit code, or `None` when Python must answer.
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
    let args = match cli::parse(args) {
        Parsed::Run(args) => args,
        Parsed::NotPorted(command) => {
            let message =
                format!("`{command}` is not ported to Rust yet; run it with MEM_IMPL=python");
            return Some(refuse(NAME, &message));
        }
        Parsed::Exit(code) => return Some(code),
    };
    if let Some(code) = crate::driver::codex::refuse_codex(NAME, args.runner.as_deref(), env) {
        return Some(code);
    }
    window::run(&args, env, crate::driver::env::process_vars()?)
}
