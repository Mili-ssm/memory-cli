//! The command line of `mem-auto` and the values of its options (`budget_of`, `threshold_of`).

use super::NAME;
use crate::driver::EXIT_USAGE;
use clap::error::ErrorKind;
use clap::{Arg, ArgAction};
use mem_core::py;
use std::ffi::OsString;

/// USD per run.
pub(super) const DEFAULT_BUDGET: f64 = 2.0;
/// New memories and notes that start a run.
pub(super) const DEFAULT_THRESHOLD: i64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    Run,
    Status,
    Ack,
    Due,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Args {
    pub command: Option<Command>,
    pub store: Option<String>,
    pub claude: Option<String>,
    /// The text given: [`budget_of`] reads it.
    pub budget: Option<String>,
    /// The text given: [`threshold_of`] reads it.
    pub threshold: Option<String>,
    pub runner: Option<String>,
    pub self_check: bool,
}

pub(super) enum Parsed {
    Run(Args),
    /// The exit code of a call that ends here: help, a usage error.
    Exit(i32),
}

/// `jobs.budget_of`: a finite number above 0, else the default.
pub(super) fn budget_of(text: Option<&str>) -> f64 {
    text.and_then(py::float)
        .filter(|number| number.is_finite() && *number > 0.0)
        .unwrap_or(DEFAULT_BUDGET)
}

/// `int(text)` when it is above 0, else the default. A number too large for this build counts as very large.
pub(super) fn threshold_of(text: Option<&str>) -> i64 {
    let Some(text) = text else {
        return DEFAULT_THRESHOLD;
    };
    let text = py::strip(text);
    let digits = text.strip_prefix('+').unwrap_or(text);
    // `int` takes single underscores between digits
    let whole = !digits.is_empty()
        && digits
            .split('_')
            .all(|run| !run.is_empty() && run.bytes().all(|b| b.is_ascii_digit()));
    if !whole {
        return DEFAULT_THRESHOLD;
    }
    match digits.replace('_', "").parse::<i64>() {
        Ok(0) => DEFAULT_THRESHOLD,
        Ok(number) => number,
        Err(_) => i64::MAX,
    }
}

fn command() -> clap::Command {
    clap::Command::new(NAME)
        .about("one bounded curation run in the background, started by the SessionEnd hook")
        .disable_version_flag(true)
        .infer_long_args(true)
        .arg(Arg::new("command").value_parser(["run", "status", "ack", "due"]))
        .arg(
            Arg::new("store")
                .long("store")
                .help("default: the store `mem` resolves"),
        )
        .arg(Arg::new("claude").long("claude"))
        .arg(
            Arg::new("runner")
                .long("runner")
                .value_parser(["claude", "codex"])
                .help("claude or codex; codex is refused for this pass"),
        )
        .arg(
            Arg::new("budget")
                .long("budget")
                .allow_negative_numbers(true)
                .help("USD per run (default: the option auto_curation_budget, else 2)"),
        )
        .arg(
            Arg::new("threshold")
                .long("threshold")
                .allow_negative_numbers(true)
                .help("new records that start a run (default: the option, else 10)"),
        )
        .arg(
            Arg::new("self_check")
                .long("self-check")
                .action(ArgAction::SetTrue)
                .help("no model: prove the lock, the folder mode and the gates"),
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
    Parsed::Run(Args {
        command: found
            .get_one::<String>("command")
            .map(|word| match word.as_str() {
                "status" => Command::Status,
                "ack" => Command::Ack,
                "due" => Command::Due,
                _ => Command::Run,
            }),
        store: one("store"),
        claude: one("claude"),
        budget: one("budget"),
        threshold: one("threshold"),
        runner: one("runner"),
        self_check: found.get_flag("self_check"),
    })
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_BUDGET, DEFAULT_THRESHOLD, Parsed, budget_of, parse, threshold_of};
    use std::ffi::OsString;

    #[test]
    fn a_value_that_is_no_positive_number_is_the_default() {
        for text in [
            None,
            Some("x"),
            Some("0"),
            Some("-1"),
            Some("inf"),
            Some("nan"),
        ] {
            assert!(
                (budget_of(text) - DEFAULT_BUDGET).abs() < f64::EPSILON,
                "{text:?}"
            );
        }
        assert!((budget_of(Some("0.6")) - 0.6).abs() < f64::EPSILON);
        for text in [
            None,
            Some("x"),
            Some("0"),
            Some("-3"),
            Some("1.5"),
            Some("1__0"),
            Some(""),
        ] {
            assert_eq!(threshold_of(text), DEFAULT_THRESHOLD, "{text:?}");
        }
        assert_eq!(threshold_of(Some(" +1_0 ")), 10);
        assert_eq!(threshold_of(Some("3")), 3);
    }

    #[test]
    fn a_form_that_is_no_call_ends_with_exit_2() {
        for case in [
            &["other"][..],
            &["run", "--bogus"],
            &["run", "--runner", "x"],
        ] {
            let argv: Vec<OsString> = case.iter().map(OsString::from).collect();
            assert!(matches!(parse(&argv), Parsed::Exit(2)), "{case:?}");
        }
    }
}
