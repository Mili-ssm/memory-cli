//! The argv of `mem-settle` as argparse reads it, for the forms this port reads exactly: `run`, `status` or `ack`
//! and the options `--store`, `--claude`, `--budget`, `--minutes`, `--runner`, each with its value as the next
//! argument (`status` and `ack` use only `--store`; `run` uses all), the flag `--dry-run` (`run` only) and the flag
//! `--self-check` (with or without a command and options, which it ignores). Anything else (`--opt=value`, an abbreviation, `--help`, a value that starts with `-`, a second command, a number this port
//! does not read) is [`None`]: Python reads it.

use crate::driver::start;
use std::ffi::OsString;

/// `settle.state.DEFAULT_MINUTES`.
const DEFAULT_MINUTES: f64 = 30.0;
/// `DEFAULT_BUDGET` of `entry/settle.py` (USD).
pub(super) const DEFAULT_BUDGET: f64 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Run,
    Status,
    Ack,
}

/// What an argv asks for.
#[derive(Debug, PartialEq)]
pub(crate) enum Parsed {
    /// `--self-check`: Python answers it before reading any command, so it wins over the rest of the argv.
    SelfCheck,
    Command(Command, Args),
    /// A `--budget` that is no budget: the call ends with this message.
    Refused(String),
}

/// The arguments a command acts on, as the user gave them.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Args {
    pub store: Option<String>,
    pub claude: Option<String>,
    pub budget: Option<f64>,
    pub minutes: Option<f64>,
    pub runner: Option<String>,
    pub dry_run: bool,
}

impl Args {
    /// The `--budget` of the call, else the default.
    #[must_use]
    pub(crate) fn budget(&self) -> f64 {
        self.budget.unwrap_or(DEFAULT_BUDGET)
    }

    /// `settle.state.minutes_of`: a number from 0, else the default.
    #[must_use]
    pub(crate) fn minutes(&self) -> f64 {
        self.minutes.unwrap_or(DEFAULT_MINUTES)
    }
}

/// A plain decimal (`7`, `0.25`): the one form of a number whose `float()` and Rust's `parse` agree and cannot
/// raise or overflow.
fn decimal(text: &str) -> Option<f64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, "0"));
    let digits = |part: &str| {
        !part.is_empty() && part.len() < 16 && part.bytes().all(|b| b.is_ascii_digit())
    };
    (digits(whole) && digits(fraction)).then(|| text.parse().ok())?
}

/// What the argv asks for, or `None` to hand the call to Python.
#[must_use]
pub(crate) fn parse(args: &[OsString]) -> Option<Parsed> {
    let mut command = None;
    let mut self_check = false;
    let mut found = Args::default();
    let mut tokens = args.iter().map(|arg| arg.to_str());
    while let Some(token) = tokens.next() {
        let token = token?;
        // `--budget` as argparse takes it: a value after `=` or as the next word, and a cut option name
        let (name, inline) = token
            .split_once('=')
            .map_or((token, None), |(name, value)| (name, Some(value)));
        if name.len() > 2 && "--budget".starts_with(name) {
            let text = inline.or_else(|| tokens.next().flatten())?;
            match start::budget(text) {
                Ok(budget) => found.budget = Some(budget),
                Err(why) => return Some(Parsed::Refused(format!("argument --budget: {why}"))),
            }
            continue;
        }
        let mut value = || tokens.next().flatten().filter(|v| !v.starts_with('-'));
        match token {
            "run" | "status" | "ack" if command.is_none() => {
                command = Some(match token {
                    "run" => Command::Run,
                    "status" => Command::Status,
                    _ => Command::Ack,
                });
            }
            "--dry-run" => found.dry_run = true,
            "--self-check" => self_check = true,
            "--store" => found.store = Some(value().filter(|v| !v.is_empty())?.to_owned()),
            "--claude" => found.claude = Some(value()?.to_owned()),
            "--minutes" => found.minutes = Some(decimal(value()?)?),
            "--runner" => {
                found.runner = Some(
                    value()
                        .filter(|v| matches!(*v, "claude" | "codex"))?
                        .to_owned(),
                );
            }
            _ => return None,
        }
    }
    if self_check {
        return Some(Parsed::SelfCheck);
    }
    Some(Parsed::Command(command?, found))
}

#[cfg(test)]
mod tests {
    use super::{Args, Command, DEFAULT_BUDGET, DEFAULT_MINUTES, Parsed, parse};
    use std::ffi::OsString;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_exact_forms_are_read_in_any_order() {
        let Some(Parsed::Command(command, args)) = parse(&argv(&[
            "--minutes",
            "0",
            "run",
            "--store",
            "/s",
            "--budget",
            "0.6",
        ])) else {
            panic!("a command");
        };
        assert_eq!(command, Command::Run);
        assert_eq!(
            (args.store.as_deref(), args.minutes, args.budget),
            (Some("/s"), Some(0.0), Some(0.6))
        );
        assert!(matches!(
            parse(&argv(&["status"])),
            Some(Parsed::Command(Command::Status, _))
        ));
        for form in [
            &["--self-check"][..],
            &["run", "--self-check"],
            &["--store", "/s", "--self-check", "status"],
        ] {
            assert_eq!(parse(&argv(form)), Some(Parsed::SelfCheck), "{form:?}");
        }
        let Some(Parsed::Command(command, args)) =
            parse(&argv(&["ack", "--runner", "claude", "--claude", ""]))
        else {
            panic!("a command");
        };
        assert_eq!(command, Command::Ack);
        assert_eq!(
            (args.runner.as_deref(), args.claude.as_deref()),
            (Some("claude"), Some(""))
        );
    }

    #[test]
    fn a_budget_that_is_no_positive_number_is_refused_by_name() {
        for case in [
            &["run", "--budget", "-1"][..],
            &["run", "--budget=0"],
            &["run", "--bud", "x", "--bogus"],
        ] {
            let Some(Parsed::Refused(why)) = parse(&argv(case)) else {
                panic!("a refusal: {case:?}");
            };
            assert!(why.starts_with("argument --budget: "), "{why}");
        }
        let none = Args::default();
        assert!((none.budget() - DEFAULT_BUDGET).abs() < f64::EPSILON);
        assert!((none.minutes() - DEFAULT_MINUTES).abs() < f64::EPSILON);
    }

    #[test]
    fn what_python_reads_otherwise_is_left_to_it() {
        for case in [
            &[][..],
            &["run", "--minutes=0"],
            &["run", "--min", "0"],
            &["run", "--budget"],
            &["run", "--store", ""],
            &["run", "status"],
            &["run", "--runner", "other"],
            &["--help"],
            &["run", "--"],
            &["run", "extra"],
        ] {
            assert!(parse(&argv(case)).is_none(), "{case:?}");
        }
    }
}
