//! `mem-synthesize` for topics (`synthesize/cli.py`, `topics.py`, `pipeline.py`): write a synthesis for each topic
//! that has none, check it, let one fixer repair what the checker found, and put back what the fixer changed outside
//! the parts it reported. One model session per step, one spend ledger for the whole run.
//!
//! Served: the topic forms (`--topic`, the topics `mem curate --notes` lists, `--budget`, `--dry-run`, `--store`,
//! `--claude`, `--runner`, `--no-references`) with their reference step, `--backfill` and `--self-check` (the checks of
//! `synthesize/cli.py::self_check` on this binary's own code, with the whole fake-`claude` run replaced by its rules
//! checked in process). Left to Python, before anything is written: `MEM_IMPL=python`, an environment variable that is
//! no text, and a `--self-check` in an installation this port cannot read.
//!
//! A real run installs the interrupt handlers (`mem_core::platform::interrupt`): the session and the `mem` call in
//! progress stop, the run is not counted as a failure of its topic, nothing after the step starts, and the exit code is
//! 128 plus the signal.
//!
//! A model's answer, its files and its report are untrusted: an odd one gives what Python gives (a failed topic, a
//! row in the table), never a panic.

mod backfill;
mod cli;
mod guard;
mod lean;
mod pipeline;
mod references;
mod run;
mod self_check;
mod topic;

use crate::driver::{EXIT_USAGE, refuse};
use crate::protocol::{self, Preflight};
use cli::Parsed;
use mem_core::config::{self, Env, STORE_MARKER};
use mem_core::files::{is_file, resolve};
use std::ffi::OsString;
use std::path::PathBuf;

const NAME: &str = "mem-synthesize";

/// `entry/synthesize.py::main` for the argv `args`: the exit code, or `None` when Python must answer.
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
        Parsed::SelfCheck => {
            return self_check::answer(env, crate::driver::env::process_vars()?);
        }
        Parsed::Exit(code) => return Some(code),
    };
    if let Some(code) = codex_refused(&args, env) {
        return Some(code);
    }
    let Some(store) = store_of(&args, env) else {
        return Some(EXIT_USAGE);
    };
    Some(match &args.backfill {
        Some(handles) => backfill::run(&args, handles, &store, env),
        None => run::topics(&args, &store, env),
    })
}

fn codex_refused(args: &cli::Args, env: &Env) -> Option<i32> {
    crate::driver::codex::refuse_codex(NAME, args.runner.as_deref(), env)
}

/// The store the run is about (`--store`, else the one `mem` resolves) when it is a writable one; else the message
/// is printed and `None` returned.
fn store_of(args: &cli::Args, env: &Env) -> Option<PathBuf> {
    let found = match &args.store {
        Some(raw) => config::expand_user(raw, env)
            .ok()
            .map(|path| resolve(&path)),
        None => config::resolve_store(None, env).ok().flatten(),
    };
    match found {
        Some(store) if is_file(&store.join(STORE_MARKER)) => Some(store),
        other => {
            let shown =
                other.map_or_else(|| "None".to_owned(), |s| s.to_string_lossy().into_owned());
            refuse(NAME, &format!("no writable store at {shown}"));
            None
        }
    }
}
