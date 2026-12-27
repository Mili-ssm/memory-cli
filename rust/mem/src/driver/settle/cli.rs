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
    /// `--self-check` wins over the rest of the argv.
    SelfCheck,
    Command(Command, Args),
    /// A line that is not read: the call ends with this message.
    Refused(String),
    Help,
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

/// What `--help` prints.
pub(super) const HELP: &str = r#"usage: mem-settle [-h] [--store STORE] [--claude CLAUDE] [--budget BUDGET]
                  [--runner {claude,codex}] [--minutes MINUTES] [--dry-run]
                  [--self-check]
                  [{run,status,ack}]

mem-settle: one bounded settling run in the background (plan
2026-11-17-memory-seamless, stage W).

positional arguments:
  {run,status,ack}

options:
  -h, --help            show this help message and exit
  --store STORE         default: the store `mem` resolves (MEM_STORE, else the
                        default)
  --claude CLAUDE
  --budget BUDGET       USD per run (default 0.25)
  --runner {claude,codex}
                        claude or codex; outranks MEM_RUNNER, the runner
                        config file and the plugin option (default claude)
  --minutes MINUTES     a run starts only when the last apply ended more than
                        this long ago (default 30; 0 at the end of a session)
  --dry-run             say whether `run` would start; change nothing
  --self-check          no model: prove the lock, the gates and the tool list
"#;

const OPTIONS: [&str; 8] = [
    "--store",
    "--claude",
    "--budget",
    "--runner",
    "--minutes",
    "--dry-run",
    "--self-check",
    "--help",
];

/// What the argv asks for, read as argparse reads it: `--opt=value` and a cut option name are taken.
#[must_use]
pub(crate) fn parse(args: &[OsString]) -> Parsed {
    read(args).unwrap_or_else(Parsed::Refused)
}

fn read(args: &[OsString]) -> Result<Parsed, String> {
    let mut command = None;
    let mut self_check = false;
    let mut found = Args::default();
    let mut tokens = args.iter().map(|arg| {
        arg.to_str()
            .ok_or_else(|| "an argument is not UTF-8 text".to_owned())
    });
    while let Some(token) = tokens.next() {
        let token = token?;
        let (name, inline) = token
            .split_once('=')
            .filter(|_| token.starts_with("--"))
            .map_or((token, None), |(name, value)| (name, Some(value)));
        let mut full = OPTIONS
            .iter()
            .filter(|option| name.len() > 2 && option.starts_with(name));
        let name = match (name, full.next(), full.next()) {
            ("-h", ..) => "--help",
            (_, Some(option), None) => option,
            _ => name,
        };
        let mut value = || match inline {
            Some(value) => Ok(value),
            None => tokens
                .next()
                .transpose()?
                .filter(|value| !value.starts_with('-'))
                .ok_or_else(|| format!("argument {name}: expected one argument")),
        };
        match name {
            "run" | "status" | "ack" if command.is_none() => {
                command = Some(match name {
                    "run" => Command::Run,
                    "status" => Command::Status,
                    _ => Command::Ack,
                });
            }
            "--help" => return Ok(Parsed::Help),
            "--dry-run" if inline.is_none() => found.dry_run = true,
            "--self-check" if inline.is_none() => self_check = true,
            "--store" => found.store = Some(value()?.to_owned()).filter(|v| !v.is_empty()),
            "--claude" => found.claude = Some(value()?.to_owned()),
            // a number from 0, else the default
            "--minutes" => {
                found.minutes = value()?
                    .trim()
                    .parse()
                    .ok()
                    .filter(|m: &f64| m.is_finite() && *m >= 0.0);
            }
            // a negative number is a value here, so that it is refused by name
            "--budget" => {
                let text = match inline {
                    Some(text) => text,
                    None => tokens
                        .next()
                        .transpose()?
                        .ok_or("argument --budget: expected one argument")?,
                };
                let budget =
                    start::budget(text).map_err(|why| format!("argument --budget: {why}"))?;
                found.budget = Some(budget);
            }
            "--runner" => {
                let runner = value()?;
                if !matches!(runner, "claude" | "codex") {
                    return Err(format!(
                        "argument --runner: invalid choice: '{runner}' (choose from 'claude', 'codex')"
                    ));
                }
                found.runner = Some(runner.to_owned());
            }
            _ => return Err(format!("unrecognized arguments: {token}")),
        }
    }
    if self_check {
        return Ok(Parsed::SelfCheck);
    }
    let command = command.ok_or("a command is required")?;
    Ok(Parsed::Command(command, found))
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
        let Parsed::Command(command, args) = parse(&argv(&[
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
            Parsed::Command(Command::Status, _)
        ));
        for form in [
            &["--self-check"][..],
            &["run", "--self-check"],
            &["--store", "/s", "--self-check", "status"],
        ] {
            assert_eq!(parse(&argv(form)), Parsed::SelfCheck, "{form:?}");
        }
        let Parsed::Command(command, args) =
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
            let Parsed::Refused(why) = parse(&argv(case)) else {
                panic!("a refusal: {case:?}");
            };
            assert!(why.starts_with("argument --budget: "), "{why}");
        }
        let none = Args::default();
        assert!((none.budget() - DEFAULT_BUDGET).abs() < f64::EPSILON);
        assert!((none.minutes() - DEFAULT_MINUTES).abs() < f64::EPSILON);
    }

    #[test]
    fn an_equals_form_and_a_cut_name_are_read_as_argparse_reads_them() {
        for case in [
            &["run", "--minutes=0"][..],
            &["run", "--min", "0"],
            &["--runner=claude", "run"],
        ] {
            assert!(
                matches!(parse(&argv(case)), Parsed::Command(Command::Run, _)),
                "{case:?}"
            );
        }
        assert_eq!(parse(&argv(&["--help"])), Parsed::Help);
    }

    #[test]
    fn a_line_that_is_not_read_is_refused() {
        for case in [
            &[][..],
            &["run", "--budget"],
            &["run", "status"],
            &["run", "--runner", "other"],
            &["run", "--"],
            &["run", "extra"],
        ] {
            assert!(matches!(parse(&argv(case)), Parsed::Refused(_)), "{case:?}");
        }
    }
}
