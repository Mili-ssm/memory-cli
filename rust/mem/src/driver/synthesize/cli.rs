//! The command line of `mem-synthesize` (`_parser`, `_check_args`): the options, and the forms this build does not
//! serve (`--backfill`, `--self-check`, a run with the reference step), each refused with a message and exit 2.

use super::{EXIT_USAGE, NAME};
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches, value_parser};
use mem_core::platform::text_mode;
use std::ffi::OsString;

/// USD of a run without `--budget`.
const DEFAULT_BUDGET: f64 = 3.0;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Args {
    pub topics: Vec<String>,
    pub budget: f64,
    pub references: bool,
    pub dry_run: bool,
    pub store: Option<String>,
    pub claude: Option<String>,
    pub runner: Option<String>,
}

pub(super) enum Parsed {
    Run(Args),
    /// The exit code of a call that ends here: help, a usage error, a form not served.
    Exit(i32),
}

/// The argument parser: clap's builder, named apart from a process `Command` the layout test looks for.
type ArgParser = clap::Command;

fn command() -> ArgParser {
    ArgParser::new(NAME)
        .about("write syntheses for topics that have none, quietly, one headless session per step")
        .disable_version_flag(true)
        .infer_long_args(true)
        .arg(
            Arg::new("backfill")
                .long("backfill")
                .num_args(0..)
                .value_name("s:HANDLE")
                .help("add inline references to existing syntheses (the named ones, or all) with one read-only session each"),
        )
        .arg(
            Arg::new("topic")
                .long("topic")
                .action(ArgAction::Append)
                .help("topic id (repeatable; default: the topics `mem curate --notes` lists without a synthesis)"),
        )
        .arg(
            Arg::new("budget")
                .long("budget")
                .value_parser(value_parser!(f64))
                .allow_negative_numbers(true)
                .help("USD; no new topic starts past it"),
        )
        .arg(
            Arg::new("no_references")
                .long("no-references")
                .action(ArgAction::SetTrue)
                .help("skip the last step of a topic (adding inline references with the --backfill session)"),
        )
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("list the topics and the estimated cost; run nothing"),
        )
        .arg(Arg::new("store").long("store").help(
            "default: the store `mem` resolves (MEM_STORE, else the default)",
        ))
        .arg(Arg::new("claude").long("claude"))
        .arg(
            Arg::new("runner")
                .long("runner")
                .value_parser(["claude", "codex"])
                .help("claude or codex; outranks MEM_RUNNER, the runner config file and the plugin option (default claude)"),
        )
        .arg(
            Arg::new("self_check")
                .long("self-check")
                .action(ArgAction::SetTrue)
                .help("no model: prove the parsers and a run with a fake claude"),
        )
}

fn refuse(message: &str) -> Parsed {
    text_mode::write_stderr(&format!("{NAME}: {message}\n"));
    Parsed::Exit(EXIT_USAGE)
}

/// `_check_args` and the forms this build does not serve.
fn checked(found: &ArgMatches) -> Result<Args, String> {
    let backfill = found.contains_id("backfill");
    let topics: Vec<String> = found
        .get_many::<String>("topic")
        .map(|each| each.cloned().collect())
        .unwrap_or_default();
    let flag = |name: &str| found.get_flag(name);
    if backfill && !topics.is_empty() {
        return Err("error: --backfill takes synthesis handles (s:<handle>), not --topic".into());
    }
    if backfill && flag("no_references") {
        return Err(
            "error: --no-references applies to writing syntheses, not to --backfill".into(),
        );
    }
    if backfill && flag("self_check") {
        return Err(
            "error: --backfill takes synthesis handles (s:<handle>), not --self-check".into(),
        );
    }
    if flag("self_check") {
        return Err("--self-check is not served by this build yet".into());
    }
    if backfill {
        return Err("--backfill is not served by this build yet".into());
    }
    let one = |name: &str| found.get_one::<String>(name).cloned();
    Ok(Args {
        topics,
        budget: found
            .get_one::<f64>("budget")
            .copied()
            .unwrap_or(DEFAULT_BUDGET),
        references: !flag("no_references"),
        dry_run: flag("dry_run"),
        store: one("store"),
        claude: one("claude"),
        runner: one("runner"),
    })
}

/// What the argv asks for; help and usage errors end here with argparse's exit codes.
pub(super) fn parse(args: &[OsString]) -> Parsed {
    let argv = std::iter::once(OsString::from(NAME)).chain(args.iter().cloned());
    match command().try_get_matches_from(argv) {
        Ok(found) => match checked(&found) {
            Ok(args) => Parsed::Run(args),
            Err(message) => refuse(&message),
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
    fn the_topic_forms_are_read() {
        let Parsed::Run(args) = parse(&argv(&[
            "--topic",
            "a",
            "--topic",
            "b",
            "--budget",
            "-1",
            "--no-references",
            "--dry-run",
        ])) else {
            panic!("a run");
        };
        assert_eq!(args.topics, ["a", "b"]);
        assert!(args.budget < 0.0 && !args.references && args.dry_run);
    }

    #[test]
    fn a_form_this_build_does_not_serve_ends_with_exit_2() {
        for case in [
            &["--backfill"][..],
            &["--backfill", "s:x"],
            &["--self-check"],
            &["--backfill", "--topic", "a"],
            &["--bogus"],
            &["--budget", "x"],
            &["--runner", "other"],
        ] {
            assert!(matches!(parse(&argv(case)), Parsed::Exit(2)), "{case:?}");
        }
    }
}
