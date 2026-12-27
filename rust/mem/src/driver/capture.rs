//! `mem-capture` (`entry/capture.py`): `run` reads one window of a transcript ([`window`]), and with `--write`
//! applies what it kept ([`apply`]); `auto` ([`auto`]) and `sweep` ([`sweep`]) are what the hooks start; `exclude`
//! and `ack` ([`manage`]) are the owner's. The extract, the checks, the limits and the `mem` command lines are
//! `mem_core::capture`.
//!
//! Left to Python, before anything is written: `MEM_IMPL=python`, an environment variable that is no text, no home
//! folder, and a project or a store whose memories this port cannot read as Python does (`auto` hands it the hook's
//! input it has read).
//!
//! A run that starts sessions installs the interrupt handlers: the session and the `mem` call in progress stop, the
//! work folder is removed, nothing more is saved and the exit code is 128 plus the signal.

mod apply;
mod auto;
mod cli;
mod manage;
mod sweep;
mod window;

use crate::driver::start;
use crate::protocol::{self, Preflight};
use cli::Parsed;
use mem_core::config::{Env, state_dir};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{IsTerminal as _, Read as _};

const NAME: &str = "mem-capture";
/// The plugin option that lets a hook capture.
const OPTION: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE";

/// `entry/capture.py::main` for the argv `args`: the exit code, or `None` when Python must answer.
#[must_use]
pub fn answer(args: &[OsString], env: &Env) -> i32 {
    match protocol::preflight(env) {
        Preflight::Go => {}
        Preflight::Refused(refusal) => return refusal.print(),
    }
    let parsed = cli::parse(args);
    let runner = match &parsed {
        Parsed::Run(run) => run.runner.as_deref(),
        Parsed::Hook(hook) => hook.runner.as_deref(),
        Parsed::Exit(code) => return *code,
        Parsed::Exclude(_) | Parsed::Ack => return or_cannot_run(manage::answer(&parsed, env)),
    };
    if let Some(code) = crate::driver::codex::refuse_codex(NAME, runner, env) {
        return code;
    }
    let Some(vars) = crate::driver::env::process_vars() else {
        return crate::driver::refuse(NAME, "an environment variable is not UTF-8 text");
    };
    let answered = match parsed {
        Parsed::Run(run) => window::run(&run, env, vars),
        Parsed::Hook(hook) => background(&hook, env, vars),
        Parsed::Exit(code) => Some(code),
        Parsed::Exclude(_) | Parsed::Ack => manage::answer(&parsed, env),
    };
    or_cannot_run(answered)
}

/// The exit code `answered`, or the refusal of a call that cannot be made.
fn or_cannot_run(answered: Option<i32>) -> i32 {
    answered.unwrap_or_else(|| {
        crate::driver::refuse(
            NAME,
            "cannot run: check the transcript, --project, --out and the memory folders, and their permissions",
        )
    })
}

/// What a background run works with.
struct Host<'a> {
    env: &'a Env,
    vars: HashMap<String, String>,
    /// The data folder.
    data: std::path::PathBuf,
    claude: Option<String>,
}

fn background(hook: &cli::Hook, env: &Env, vars: HashMap<String, String>) -> Option<i32> {
    let host = Host {
        env,
        vars,
        data: state_dir(env)?,
        claude: start::claude_of(hook.claude.as_deref(), env),
    };
    if env.get_exact(OPTION) != Some("true") {
        return Some(0);
    }
    let input = read_input();
    Some(match &hook.trigger {
        Some(trigger) => auto::hook(&host, trigger, &input),
        None => sweep::hook(&host, &input),
    })
}

/// The hook's standard input, whole as Python's `json.load` reads it; empty for a terminal or an input that cannot be read.
fn read_input() -> Vec<u8> {
    let mut bytes = Vec::new();
    let stdin = std::io::stdin();
    if !stdin.is_terminal() && stdin.lock().read_to_end(&mut bytes).is_err() {
        bytes.clear();
    }
    bytes
}
