//! The command line of `mem-integrate` (`_parser`, `main`'s argument checks).

use super::NAME;
use crate::driver::{EXIT_USAGE, refuse};
use clap::error::ErrorKind;
use clap::{Arg, ArgAction};
use mem_core::py;
use std::ffi::OsString;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Run,
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Args {
    pub command: Option<Command>,
    pub store: Option<String>,
    /// `--claude`: none given means the default the call computes.
    pub claude: Option<String>,
    pub undo: Option<String>,
    /// The text given: [`budget_of`] reads it.
    pub budget: Option<String>,
    pub runner: Option<String>,
    pub dry_run: bool,
    pub self_check: bool,
}

pub(super) enum Parsed {
    Run(Args),
    /// The exit code of a call that ends here: help, a usage error.
    Exit(i32),
}

/// `_budget_arg`: the text when it is a finite number above 0.
fn budget_arg(text: &str) -> Result<String, String> {
    match py::float(text) {
        Some(number) if number.is_finite() && number > 0.0 => Ok(text.to_owned()),
        _ => Err(format!("{text:?} is not a finite number above 0")),
    }
}

fn command() -> clap::Command {
    clap::Command::new(NAME)
        .about("join loose knowledge notes to the parts of syntheses with two cheap read-only sessions each")
        .disable_version_flag(true)
        .infer_long_args(true)
        .arg(Arg::new("command").value_parser(["run", "status"]))
        .arg(Arg::new("store").long("store").help("default: the store `mem` resolves"))
        .arg(Arg::new("claude").long("claude"))
        .arg(
            Arg::new("undo")
                .long("undo")
                .value_name("RUN")
                .help("undo the groups of run RUN, newest first"),
        )
        .arg(
            Arg::new("budget")
                .long("budget")
                .allow_negative_numbers(true)
                .value_parser(budget_arg)
                .help("USD per run (default 0.5)"),
        )
        .arg(
            Arg::new("runner")
                .long("runner")
                .value_parser(["claude", "codex"])
                .help("claude or codex; codex is refused for this pass"),
        )
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("list what would run; start and change nothing"),
        )
        .arg(
            Arg::new("self_check")
                .long("self-check")
                .action(ArgAction::SetTrue)
                .help("no model: prove the briefs, parser and flow"),
        )
}

/// What the argv asks for; help and usage errors end here with argparse's exit codes.
pub(super) fn parse(args: &[OsString]) -> Parsed {
    let line = std::iter::once(OsString::from(NAME)).chain(args.iter().cloned());
    let found = match command().try_get_matches_from(line) {
        Ok(found) => found,
        Err(error) => {
            let _ = error.print();
            return Parsed::Exit(if error.kind() == ErrorKind::DisplayHelp {
                0
            } else {
                EXIT_USAGE
            });
        }
    };
    let one = |name: &str| found.get_one::<String>(name).cloned();
    let given = Args {
        command: found.get_one::<String>("command").map(|word| {
            if word == "status" {
                Command::Status
            } else {
                Command::Run
            }
        }),
        store: one("store"),
        claude: one("claude"),
        undo: one("undo").filter(|run| !run.is_empty()),
        budget: one("budget"),
        runner: one("runner"),
        dry_run: found.get_flag("dry_run"),
        self_check: found.get_flag("self_check"),
    };
    if !given.self_check && given.command.is_none() && given.undo.is_none() {
        return Parsed::Exit(refuse(NAME, "error: a command or --undo RUN is required"));
    }
    Parsed::Run(given)
}

#[cfg(test)]
mod tests {
    use super::{Command, Parsed, parse};
    use std::ffi::OsString;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_forms_are_read() {
        let Parsed::Run(args) = parse(&argv(&[
            "run",
            "--dry-run",
            "--budget",
            "1_0",
            "--store",
            "s",
        ])) else {
            panic!("a run");
        };
        assert_eq!(args.command, Some(Command::Run));
        assert!(args.dry_run);
        assert_eq!(args.budget.as_deref(), Some("1_0"));
        let Parsed::Run(args) = parse(&argv(&["--undo", "r1"])) else {
            panic!("an undo")
        };
        assert_eq!(args.undo.as_deref(), Some("r1"));
        let Parsed::Run(args) = parse(&argv(&["--self-check"])) else {
            panic!("a check")
        };
        assert!(args.self_check);
    }

    #[test]
    fn a_form_that_is_no_call_ends_with_exit_2() {
        for case in [
            &[][..],
            &["--dry-run"],
            &["other"],
            &["run", "--budget", "0"],
            &["run", "--budget", "-1"],
            &["run", "--budget", "inf"],
            &["run", "--budget", "x"],
            &["run", "--runner", "other"],
            &["run", "--bogus"],
        ] {
            assert!(matches!(parse(&argv(case)), Parsed::Exit(2)), "{case:?}");
        }
    }
}
