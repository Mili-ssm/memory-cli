//! The `mem` command. The native commands are the rows of `COMMANDS`; every other argv runs the Python engine of the same installation.
//! The binary answers only what Python answers: the CLI surface does not change.
//!
//! `MEM_IMPL=python` forces the Python engine for every command, ported or not (the escape hatch, and the way the
//! parity tests compare the two). Once a command is ported, `ported` handles it before the fallback is tried.

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the binary is the one crate that talks to the terminal"
)]

use admin::{
    history_commit, history_merge_file, init, install_command, lifetimes, projects, projects_link,
    projects_unlink, terms,
};
use cli::Handled;
use diagnostics::{protocol, report};
use hooks::{compact_log, hook, session_index, signal};
use mem::fallback;
use mem::protocol::{Preflight, preflight};
use mem_core::config::Env;
use mem_core::memories::{Deferral, Kind};
use memory::{
    confirm, curate, mark, memories, moves, pairs, promote, remember, rules, settle, triage,
};
use read::{
    check, find, index, passages, related, review, search, search_eval, show, stats, topics,
};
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

type Command = fn(&[OsString]) -> Handled;

/// The native commands, tried in this order; each module documents what it answers and hands back the rest.
const COMMANDS: &[Command] = &[
    hook::run,
    confirm::run,
    curate::run,
    memories::run,
    rules::run,
    remember::run,
    mark::run,
    moves::run,
    promote::run,
    settle::run,
    pairs::run,
    triage::run,
    memory::edit::run,
    edit::new::run,
    edit::rename::run,
    edit::synthesis::run,
    edit::project_synthesis::run,
    edit::split::run,
    edit::integrate::run,
    edit::unify::run,
    edit::note::run,
    edit::import::run,
    edit::fetch_sources::run,
    show::run,
    find::run,
    index::run,
    check::run,
    history_commit::run,
    history_merge_file::run,
    init::run,
    install_command::run,
    lifetimes::run,
    projects::run,
    projects_link::run,
    projects_unlink::run,
    terms::run,
    search::run,
    session_index::run,
    compact_log::run,
    signal::run,
    protocol::run,
    report::run,
    passages::run,
    related::run,
    review::run,
    search_eval::run,
    stats::run,
    topics::run,
];

/// Runs a ported command and returns its exit code, or why Python runs the call. The hidden test-only probes
/// (`parity.rs`) take precedence over the native commands. A command that does not know the call hands it over bare,
/// so the first deferral that says something is the one reported; a call nobody knows is `Unported`.
fn ported(args: &[OsString]) -> Handled {
    let mut why = Deferral::bare();
    for command in std::iter::once::<Command>(parity::run).chain(COMMANDS.iter().copied()) {
        match command(args) {
            Ok(code) => return Ok(code),
            Err(deferral) if why == Deferral::bare() => why = deferral,
            Err(_) => {}
        }
    }
    Err(if why == Deferral::bare() {
        Deferral::new(Kind::Unported, "a command this port does not answer")
    } else {
        why
    })
}

/// Whether `MEM_IMPL=python` forces the Python engine (a value that is not text is no `python`).
fn python_forced(env: &Env) -> bool {
    env.get("MEM_IMPL") == Some("python")
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let env = Env::from_process();
    if let Some(code) = mem::driver::run_entry(&args, &env) {
        std::process::exit(code);
    }
    let why = if python_forced(&env) {
        Deferral::unclassified("MEM_IMPL=python forces the Python engine")
    } else {
        match preflight(&env) {
            // the native commands read the canonical spelling; Python gets the original line below
            Preflight::Go => {
                if let Some(code) = cli::usage_refused(&args) {
                    std::process::exit(code);
                }
                let canonical = cli::canonical(&args);
                match ported(&canonical) {
                    Ok(code) => std::process::exit(code),
                    // a line argparse refuses, or a help request: answered with this binary's own text
                    Err(why) => cli::refused_root(&canonical)
                        .or_else(|| cli::usage_answer(&args))
                        .or_else(|| cli::refused_input(&why, &env))
                        .or_else(|| cli::refused_form(&why, &args))
                        .map_or(why, |code| std::process::exit(code)),
                }
            }
            Preflight::Refused(refusal) => std::process::exit(refusal.print()),
            Preflight::Defer(why) => Deferral::new(Kind::Unported, why),
        }
    };
    std::process::exit(fallback::run(&args, stdin::kept(), &why));
}

#[cfg(test)]
mod tests {
    use super::{ported, python_forced};
    use mem_core::config::Env;
    use mem_core::memories::Kind;
    use std::ffi::OsString;

    #[test]
    fn a_call_no_command_knows_is_unported() {
        let why = ported(&[OsString::from("no-such-command")]).unwrap_err();
        assert_eq!(why.kind, Kind::Unported);
        assert!(!why.why.is_empty());
    }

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
