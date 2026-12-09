//! The argv of `mem-settle` as argparse reads it, for the forms this port reads exactly: `run`, `status` or `ack`
//! and the options `--store`, `--claude`, `--budget`, `--minutes`, `--runner`, each with its value as the next
//! argument (only `--store` matters to `status` and `ack`; the others are checked as argparse would and dropped). Anything else (`--dry-run`, `--self-check`, `--opt=value`, an abbreviation, `--help`, a value that
//! starts with `-`, a second command, a number this port does not read) is [`None`]: Python reads it.

use std::ffi::OsString;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Run,
    Status,
    Ack,
}

/// The arguments a command acts on, as the user gave them.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Args {
    pub store: Option<String>,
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

/// The command and its arguments, or `None` to hand the call to Python.
#[must_use]
pub(crate) fn parse(args: &[OsString]) -> Option<(Command, Args)> {
    let mut command = None;
    let mut found = Args::default();
    let mut tokens = args.iter().map(|arg| arg.to_str());
    while let Some(token) = tokens.next() {
        let token = token?;
        let mut value = || tokens.next().flatten().filter(|v| !v.starts_with('-'));
        match token {
            "run" | "status" | "ack" if command.is_none() => {
                command = Some(match token {
                    "run" => Command::Run,
                    "status" => Command::Status,
                    _ => Command::Ack,
                });
            }
            "--store" => found.store = Some(value().filter(|v| !v.is_empty())?.to_owned()),
            "--claude" => {
                value()?;
            }
            "--budget" | "--minutes" => {
                decimal(value()?)?;
            }
            "--runner" => {
                value().filter(|v| matches!(*v, "claude" | "codex"))?;
            }
            _ => return None,
        }
    }
    Some((command?, found))
}

#[cfg(test)]
mod tests {
    use super::{Command, parse};
    use std::ffi::OsString;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_exact_forms_are_read_in_any_order() {
        let (command, args) = parse(&argv(&[
            "--minutes",
            "0",
            "run",
            "--store",
            "/s",
            "--budget",
            "0.6",
        ]))
        .unwrap();
        assert_eq!(command, Command::Run);
        assert_eq!(args.store.as_deref(), Some("/s"));
        assert_eq!(parse(&argv(&["status"])).unwrap().0, Command::Status);
        assert_eq!(
            parse(&argv(&["ack", "--runner", "claude"])).unwrap().0,
            Command::Ack
        );
    }

    #[test]
    fn what_python_reads_otherwise_is_left_to_it() {
        for case in [
            &[][..],
            &["--dry-run", "run"],
            &["run", "--self-check"],
            &["run", "--minutes=0"],
            &["run", "--min", "0"],
            &["run", "--budget", "-1"],
            &["run", "--budget", "1e3"],
            &["run", "--budget", "x"],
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
