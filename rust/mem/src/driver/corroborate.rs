//! `mem-corroborate` (`entry/corroborate.py`, `corroborate/state.py`): the journal of a run, `undo`, `status` and
//! `ack`, `run`, `fill`, `reword`, `digest`, `auto` and `--self-check`.
//!
//! The journal, the saved copies and `seen.json` are read and written as Python reads and writes them: each version
//! undoes the runs of the other.

pub mod applier;
pub mod ask;
pub mod ask_file;
mod auto;
pub mod briefs;
mod digest;
pub mod fill;
pub mod journal;
mod judge;
mod pass;
pub mod reword;
mod run;
mod shared;
#[cfg(test)]
mod state_tests;
mod status;
mod undo;
pub mod world;

use crate::driver::start;
use crate::driver::{EXIT_USAGE, refuse};
use crate::protocol::{self, Preflight};
use clap::error::ErrorKind;
use clap::{Arg, ArgAction};
use mem_core::config::{self, Env};
use std::ffi::OsString;
use std::path::PathBuf;

const NAME: &str = "mem-corroborate";

/// `entry/corroborate.py::main` for the argv `args`: the exit code, or `None` when Python must answer
/// (`MEM_IMPL=python`, or a protocol the preflight defers).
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
    Some(match parse(args) {
        Ok(call) => dispatch(&call, env),
        Err(code) => code,
    })
}

#[derive(Debug, PartialEq)]
enum Call {
    Run(Box<run::Options>),
    Undo(OsString),
    Status,
    Ack,
    Fill(Box<fill::Args>),
    Digest(digest::Args),
    Reword(Box<reword::Args>),
    Auto(auto::Args),
    SelfCheck,
}

fn command() -> clap::Command {
    clap::Command::new(NAME)
        .about("the corroboration pass over the lessons")
        .disable_version_flag(true)
        .disable_help_subcommand(true)
        .infer_long_args(true)
        .arg(
            Arg::new("self_check")
                .long("self-check")
                .action(ArgAction::SetTrue)
                .help("no model: check that this installation works here"),
        )
        .subcommand(run_command())
        .subcommand(
            clap::Command::new("undo")
                .about("put back the files a run changed")
                .arg(
                    Arg::new("stamp")
                        .required(true)
                        .value_parser(clap::value_parser!(OsString)),
                ),
        )
        .subcommand(clap::Command::new("status").about("the last run"))
        .subcommand(clap::Command::new("ack").about("clear the failure line"))
        .subcommand(fill::subcommand())
        .subcommand(digest::command())
        .subcommand(reword::subcommand())
        .subcommand(auto::subcommand())
}

fn run_command() -> clap::Command {
    let text = |name: &'static str| Arg::new(name).long(name).allow_hyphen_values(true);
    let path = |name: &'static str| text(name).value_parser(clap::value_parser!(OsString));
    clap::Command::new("run")
        .about("match the lessons by meaning and apply the verified groups")
        .infer_long_args(true)
        .arg(text("claude"))
        .arg(text("runner").value_parser(["claude", "codex"]))
        .arg(start::budget_arg().help("USD per session (default 0.25)"))
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("run both sessions; write the plan to --out and change nothing else"),
        )
        .arg(path("out").help(
            "with --dry-run: the file for the proposal, the verdicts and the planned actions",
        ))
        .arg(
            path("groups")
                .help("apply a reviewed file in the model's format; starts no model session"),
        )
}

fn run_options(given: &clap::ArgMatches) -> run::Options {
    let text = |name: &str| given.get_one::<String>(name).cloned();
    let path = |name: &str| given.get_one::<OsString>(name).cloned();
    run::Options {
        claude: text("claude"),
        runner: text("runner"),
        budget: given.get_one::<f64>("budget").copied(),
        groups: path("groups"),
        dry_run: given.get_flag("dry_run"),
        out: path("out"),
    }
}

/// What the argv asks for; help and usage errors are the exit code of the call.
fn parse(args: &[OsString]) -> Result<Call, i32> {
    let line = std::iter::once(OsString::from(NAME)).chain(args.iter().cloned());
    let found = command().try_get_matches_from(line).map_err(|error| {
        let _ = error.print();
        if error.kind() == ErrorKind::DisplayHelp {
            0
        } else {
            EXIT_USAGE
        }
    })?;
    if found.get_flag("self_check") {
        return Ok(Call::SelfCheck);
    }
    match found.subcommand() {
        Some(("run", given)) => Ok(Call::Run(Box::new(run_options(given)))),
        Some(("status", _)) => Ok(Call::Status),
        Some(("ack", _)) => Ok(Call::Ack),
        Some(("reword", given)) => Ok(Call::Reword(Box::new(reword::args_of(given)))),
        Some(("fill", given)) => Ok(Call::Fill(Box::new(fill::args_of(given)))),
        Some(("digest", given)) => Ok(Call::Digest(digest::Args::of(given))),
        Some(("undo", given)) => given
            .get_one::<OsString>("stamp")
            .map(|stamp| Call::Undo(stamp.clone()))
            .ok_or(EXIT_USAGE),
        Some(("auto", given)) => Ok(Call::Auto(auto::args_of(given))),
        Some(_) | None => Err(refuse(NAME, "error: a command is required")),
    }
}

fn dispatch(call: &Call, env: &Env) -> i32 {
    if *call == Call::SelfCheck {
        return crate::driver::self_check::command(env);
    }
    let folder = state_folder(env);
    // `auto` says nothing, whatever is missing
    if let Call::Auto(args) = call {
        return folder.map_or(0, |folder| auto::command(args, env, &folder));
    }
    let Some(folder) = folder else {
        return refuse(NAME, "no state folder");
    };
    match call {
        Call::Run(options) => run::command(folder, options, env),
        Call::Undo(stamp) => undo::command(&folder, stamp),
        Call::Status => status::show(&folder),
        Call::Ack => status::ack(&folder),
        Call::Fill(args) => fill::command(args, env, &folder),
        Call::Digest(args) => digest::command_run(args, &folder, env),
        Call::Reword(args) => reword::command(args, env, &folder),
        Call::Auto(_) | Call::SelfCheck => EXIT_USAGE,
    }
}

/// `corroborate_dir(data_dir())`.
fn state_folder(env: &Env) -> Option<PathBuf> {
    config::state_dir(env).map(|data| data.join("corroborate"))
}

#[cfg(test)]
mod tests {
    use super::{Call, parse};
    use std::ffi::OsString;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_forms_are_read() {
        assert_eq!(parse(&argv(&["undo", "r1"])), Ok(Call::Undo("r1".into())));
        assert_eq!(parse(&argv(&["status"])), Ok(Call::Status));
        assert_eq!(parse(&argv(&["ack"])), Ok(Call::Ack));
        let options = super::run::Options {
            dry_run: true,
            out: Some("f".into()),
            ..super::run::Options::default()
        };
        assert_eq!(
            parse(&argv(&["run", "--dry-run", "--out", "f"])),
            Ok(Call::Run(Box::new(options)))
        );
        assert!(matches!(
            parse(&argv(&["digest", "--dry-run", "--sheet", "s"])),
            Ok(Call::Digest(_))
        ));
        assert!(matches!(
            parse(&argv(&["auto", "--claude", "x", "--runner", "codex"])),
            Ok(Call::Auto(_))
        ));
        assert_eq!(parse(&argv(&["--self-check"])), Ok(Call::SelfCheck));
    }

    #[test]
    fn a_form_that_is_no_call_ends_with_exit_2() {
        for case in [
            &[][..],
            &["undo"],
            &["other"],
            &["status", "x"],
            &["--bogus"],
        ] {
            assert_eq!(parse(&argv(case)), Err(2), "{case:?}");
        }
    }
}
