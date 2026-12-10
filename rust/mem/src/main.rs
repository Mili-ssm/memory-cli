//! The `mem` command. `mem confirm` / `mem observe` / `mem refute` / `mem forget` / `mem restore` / `mem move` / `mem merge` / `mem supersede` / `mem distinct` of memory handles, `mem settle log` and `due` (the state file exists), `pending`, `undo` and `apply --verdicts` (merge and nothing rows), `mem triage hold` and `accept`, `mem curate` (the queue, `--project` or `--global`), `mem memories` and `mem rules` (the plain listings), `mem memory edit`, `mem new`, `mem rename`, `mem synthesis new`, `add`, `append` and `attach`, `mem synthesis split --status`, `--candidate`, `--preview` and `--apply`, `mem synthesis integrate --candidates`, `mem remember` in the project scope, `mem show` of notes, `mem check`, `mem history commit` (no `--hook`, no push), `mem init`, `mem lifetimes`, `mem projects link` and `unlink`, `mem terms list` and `add`, `mem project-synthesis add`, `mem find`, `mem topics`, `mem index`, `mem review`, `mem search` and `mem session-index` (without `--hook`), `mem compact-log`, `mem protocol`, `mem diagnostics`, `mem stats` and `mem hook offload-policy` / `session-env` / `session-index` / `subagent-start` are native; every other argv runs the Python engine of the same installation.
//! The binary answers only what Python answers: the CLI surface does not change.
//!
//! `MEM_IMPL=python` forces the Python engine for every command, ported or not (the escape hatch, and the way the
//! parity tests compare the two). Once a command is ported, `ported` handles it before the fallback is tried.

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the binary is the one crate that talks to the terminal"
)]

use admin::{history_commit, init, lifetimes, projects_link, projects_unlink, terms};
use diagnostics::{protocol, report};
use hooks::{compact_log, hook, session_index};
use mem::fallback;
use mem::protocol::{Preflight, preflight};
use mem_core::config::Env;
use memory::{
    confirm, curate, distinct, mark, memories, merge, moves, remember, rules, settle, supersede,
    triage,
};
use read::{check, find, index, review, search, show, stats, topics};
use std::ffi::OsString;

mod admin;
mod cli;
mod diagnostics;
mod edit;
mod hooks;
mod memory;
mod parity;
mod read;
mod stdin;

type Command = fn(&[OsString]) -> Option<i32>;

/// The native commands, tried in this order; each module documents what it answers and hands back the rest.
const COMMANDS: [Command; 38] = [
    hook::run,
    confirm::run,
    curate::run,
    memories::run,
    rules::run,
    remember::run,
    mark::run,
    moves::run,
    merge::run,
    distinct::run,
    settle::run,
    supersede::run,
    triage::run,
    memory::edit::run,
    edit::new::run,
    edit::rename::run,
    edit::synthesis::run,
    edit::project_synthesis::run,
    edit::split::run,
    edit::integrate::run,
    show::run,
    find::run,
    index::run,
    check::run,
    history_commit::run,
    init::run,
    lifetimes::run,
    projects_link::run,
    projects_unlink::run,
    terms::run,
    search::run,
    session_index::run,
    compact_log::run,
    protocol::run,
    report::run,
    review::run,
    stats::run,
    topics::run,
];

/// Runs a ported command and returns its exit code; `None` when the command is not ported. The hidden test-only
/// probes (`parity.rs`) take precedence over the native commands.
fn ported(args: &[OsString]) -> Option<i32> {
    parity::run(args).or_else(|| COMMANDS.iter().find_map(|command| command(args)))
}

/// Whether `MEM_IMPL=python` forces the Python engine (a value that is not text is no `python`).
fn python_forced(env: &Env) -> bool {
    env.get("MEM_IMPL") == Some("python")
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let env = Env::from_process();
    if !python_forced(&env) {
        match preflight(&env) {
            Preflight::Go => {
                if let Some(code) = ported(&args) {
                    std::process::exit(code);
                }
            }
            Preflight::Refused(refusal) => std::process::exit(refusal.print()),
            Preflight::Defer => {}
        }
    }
    std::process::exit(fallback::run(&args, stdin::kept()));
}

#[cfg(test)]
mod tests {
    use super::python_forced;
    use mem_core::config::Env;

    #[test]
    fn only_the_value_python_forces_the_fallback() {
        let forced =
            |pairs: &[(&str, &str)]| python_forced(&Env::from_pairs(pairs.iter().copied()));
        assert!(forced(&[("MEM_IMPL", "python")]));
        assert!(!forced(&[]));
        assert!(!forced(&[("MEM_IMPL", "rust")]));
        assert!(!forced(&[("MEM_IMPL", "python-process")]));
    }
}
