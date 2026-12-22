//! The command line of `mem-capture` (`main`, `budget_arg`).

use super::NAME;
use crate::driver::EXIT_USAGE;
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, value_parser};
use std::ffi::OsString;

/// `auto.DEFAULT_BUDGET`, USD.
const DEFAULT_BUDGET: f64 = 0.25;
const DEFAULT_MODEL: &str = "haiku";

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
    /// The window of a background run: no summary line.
    pub quiet: bool,
    /// The window of a background run: its result file lies in the data folder, wherever that is.
    pub allow_out_in_repo: bool,
}

/// What a hook's command is started with.
pub(super) struct Hook {
    /// `--trigger` of `auto`; `None` for `sweep`.
    pub trigger: Option<String>,
    pub claude: Option<String>,
    pub runner: Option<String>,
}

pub(super) enum Parsed {
    Run(Args),
    /// `auto` and `sweep`.
    Hook(Hook),
    Exclude(String),
    Ack,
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
        quiet: false,
        allow_out_in_repo: false,
    }
}

fn claude_arg() -> Arg {
    Arg::new("claude").long("claude")
}

fn runner_arg() -> Arg {
    Arg::new("runner")
        .long("runner")
        .value_parser(["claude", "codex"])
        .help("claude or codex (default claude)")
}

fn command(name: &'static str, about: &'static str) -> clap::Command {
    clap::Command::new(name)
        .about(about)
        .infer_long_args(true)
        .args_override_self(true)
}

fn other_commands() -> [clap::Command; 4] {
    [
        command(
            "auto",
            "what a hook starts: read a session from its saved offset, in the background",
        )
        .arg(
            Arg::new("trigger")
                .long("trigger")
                .required(true)
                .value_parser(["pre-compact", "session-end"]),
        )
        .arg(claude_arg())
        .arg(runner_arg()),
        command(
            "sweep",
            "what the session start launches: read sessions of the folder left open",
        )
        .arg(claude_arg())
        .arg(runner_arg()),
        command(
            "exclude",
            "permanently exclude a transcript from automatic capture",
        )
        .arg(
            Arg::new("transcript")
                .long("transcript")
                .required(true)
                .help("the session transcript path"),
        ),
        command(
            "ack",
            "clear the failure line left by a failed automatic capture",
        ),
    ]
}

fn hook(found: &ArgMatches, trigger: Option<String>) -> Parsed {
    let one = |name: &str| found.get_one::<String>(name).cloned();
    Parsed::Hook(Hook {
        trigger,
        claude: one("claude"),
        runner: one("runner"),
    })
}

/// What the argv asks for; help and usage errors end here with argparse's exit codes.
pub(super) fn parse(args: &[OsString]) -> Parsed {
    let line = std::iter::once(OsString::from(NAME)).chain(args.iter().cloned());
    let parser = clap::Command::new(NAME)
        .about("memory capture from session transcripts")
        .disable_version_flag(true)
        .disable_help_subcommand(true)
        .subcommand_required(true)
        .subcommand(run_command())
        .subcommands(other_commands());
    match parser.try_get_matches_from(line) {
        Ok(found) => match found.subcommand() {
            Some(("run", run)) => Parsed::Run(run_args(run)),
            Some(("auto", found)) => hook(found, found.get_one::<String>("trigger").cloned()),
            Some(("sweep", found)) => hook(found, None),
            Some(("exclude", found)) => Parsed::Exclude(
                found
                    .get_one::<String>("transcript")
                    .cloned()
                    .unwrap_or_default(),
            ),
            Some(("ack", _)) => Parsed::Ack,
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
    fn a_bad_form_ends_with_exit_2_and_the_hook_commands_are_read() {
        for case in [
            &["run"][..],
            &["run", "--transcript", "t", "--out", "o", "--budget", "0"],
            &["run", "--transcript", "t", "--out", "o", "--budget", "inf"],
            &["run", "--transcript", "t", "--out", "o", "--budget", "x"],
            &["auto"],
            &["auto", "--trigger", "x"],
            &["exclude"],
            &["bogus"],
            &[],
        ] {
            assert!(matches!(parse(&argv(case)), Parsed::Exit(2)), "{case:?}");
        }
        let Parsed::Hook(hook) = parse(&argv(&["auto", "--trigger", "session-end"])) else {
            panic!("a hook command");
        };
        assert_eq!(hook.trigger.as_deref(), Some("session-end"));
        assert!(matches!(parse(&argv(&["sweep"])), Parsed::Hook(h) if h.trigger.is_none()));
        assert!(matches!(parse(&argv(&["ack"])), Parsed::Ack));
    }
}
