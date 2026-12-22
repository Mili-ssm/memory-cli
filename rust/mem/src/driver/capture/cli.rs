//! The command line of `mem-capture` (`main`, `budget_arg`).

use super::NAME;
use crate::driver::EXIT_USAGE;
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, value_parser};
use std::ffi::OsString;

/// `auto.DEFAULT_BUDGET`, USD.
const DEFAULT_BUDGET: f64 = 0.25;
const DEFAULT_MODEL: &str = "haiku";
const NOT_PORTED: [&str; 4] = ["auto", "sweep", "exclude", "ack"];

#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per command-line flag"
)]
pub(super) struct Args {
    pub transcript: String,
    pub out: String,
    pub project: Option<String>,
    pub since_line: usize,
    pub forward: bool,
    pub model: String,
    pub budget: f64,
    pub claude: Option<String>,
    pub runner: Option<String>,
    pub no_rules: bool,
    pub write: bool,
    pub keep_work: bool,
}

pub(super) enum Parsed {
    Run(Args),
    NotPorted(&'static str),
    /// The exit code of a call that ends here: help or a usage error.
    Exit(i32),
}

/// A finite number above zero.
fn budget_arg(value: &str) -> Result<f64, String> {
    let number: f64 = value
        .trim()
        .parse()
        .map_err(|_| format!("not a number: '{value}'"))?;
    if number.is_finite() && number > 0.0 {
        Ok(number)
    } else {
        Err(format!("must be a positive number: '{value}'"))
    }
}

fn run_command() -> clap::Command {
    let text = |name: &'static str| Arg::new(name).long(name);
    let flag = |name: &'static str| Arg::new(name).long(name).action(ArgAction::SetTrue);
    clap::Command::new("run")
        .about("read one transcript and keep the validated candidates")
        .infer_long_args(true)
        .args_override_self(true)
        .arg(
            text("transcript")
                .required(true)
                .help("the session transcript (JSONL)"),
        )
        .arg(text("out").required(true).help("the result file (mode 0600)"))
        .arg(text("project").help(
            "project folder whose memories are the claims already recorded (default: the current directory)",
        ))
        .arg(
            text("since-line")
                .value_parser(value_parser!(i64))
                .allow_negative_numbers(true)
                .help("read the transcript after this line"),
        )
        .arg(flag("forward").help("read a window from --since-line forward, not the newest lines"))
        .arg(text("model").help("model of the session (default haiku)"))
        .arg(
            text("budget")
                .value_parser(budget_arg)
                .allow_negative_numbers(true)
                .help("USD for the session (default 0.25)"),
        )
        .arg(text("claude"))
        .arg(
            text("runner")
                .value_parser(["claude", "codex"])
                .help("claude or codex (default claude)"),
        )
        .arg(flag("no-rules").help("leave rules.txt empty (the instruction files are not given)"))
        .arg(flag("write").help("record the kept candidates in the project's memory"))
        .arg(flag("keep-work").help("keep the work folder (it holds session text)"))
}

fn run_args(found: &ArgMatches) -> Args {
    let one = |name: &str| found.get_one::<String>(name).cloned();
    Args {
        transcript: one("transcript").unwrap_or_default(),
        out: one("out").unwrap_or_default(),
        project: one("project"),
        since_line: found
            .get_one::<i64>("since-line")
            .map_or(0, |n| usize::try_from(*n).unwrap_or(0)),
        forward: found.get_flag("forward"),
        model: one("model")
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| DEFAULT_MODEL.to_owned()),
        budget: found
            .get_one::<f64>("budget")
            .copied()
            .unwrap_or(DEFAULT_BUDGET),
        claude: one("claude"),
        runner: one("runner"),
        no_rules: found.get_flag("no-rules"),
        write: found.get_flag("write"),
        keep_work: found.get_flag("keep-work"),
    }
}

/// What the argv asks for; help and usage errors end here with argparse's exit codes.
pub(super) fn parse(args: &[OsString]) -> Parsed {
    let first = args.first().and_then(|arg| arg.to_str());
    if let Some(command) = NOT_PORTED.iter().find(|name| first == Some(**name)) {
        return Parsed::NotPorted(command);
    }
    let line = std::iter::once(OsString::from(NAME)).chain(args.iter().cloned());
    let parser = clap::Command::new(NAME)
        .about("memory capture from session transcripts")
        .disable_version_flag(true)
        .disable_help_subcommand(true)
        .subcommand_required(true)
        .subcommand(run_command());
    match parser.try_get_matches_from(line) {
        Ok(found) => match found.subcommand() {
            Some(("run", run)) => Parsed::Run(run_args(run)),
            _ => Parsed::Exit(EXIT_USAGE),
        },
        Err(error) => {
            let _ = error.print();
            Parsed::Exit(if error.kind() == ErrorKind::DisplayHelp {
                0
            } else {
                EXIT_USAGE
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Parsed, parse};
    use std::ffi::OsString;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn run_reads_its_options_and_defaults() {
        let Parsed::Run(args) = parse(&argv(&[
            "run",
            "--transcript",
            "t",
            "--out=o",
            "--since-line",
            "-3",
        ])) else {
            panic!("a run");
        };
        assert_eq!((args.since_line, args.model.as_str()), (0, "haiku"));
        assert!((args.budget - 0.25).abs() < f64::EPSILON && !args.write);
    }

    #[test]
    fn a_bad_form_ends_with_exit_2_and_the_other_commands_are_named() {
        for case in [
            &["run"][..],
            &["run", "--transcript", "t", "--out", "o", "--budget", "0"],
            &["run", "--transcript", "t", "--out", "o", "--budget", "inf"],
            &["run", "--transcript", "t", "--out", "o", "--budget", "x"],
            &["bogus"],
            &[],
        ] {
            assert!(matches!(parse(&argv(case)), Parsed::Exit(2)), "{case:?}");
        }
        for name in ["auto", "sweep", "exclude", "ack"] {
            assert!(
                matches!(parse(&argv(&[name, "--x"])), Parsed::NotPorted(found) if found == name)
            );
        }
    }
}
