//! The command line of `mem-research` (`main` of `research/pipeline.py`): the options, the defaults that come from the
//! environment, and the forms this build does not serve yet, each refused with a message and exit 2.

use super::NAME;
use crate::driver::EXIT_USAGE;
use clap::error::ErrorKind;
use clap::{Arg, ArgAction, ArgMatches};
use mem_core::config::Env;
use mem_core::platform::executables;
use std::ffi::OsString;

pub(super) const DEPTHS: [&str; 3] = ["memory", "contrast", "deep"];
const DEFAULT_DEPTH: &str = "contrast";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Args {
    pub question: Option<String>,
    pub depth: String,
    /// `--contrast`: the notes the owner names; the second half uses them.
    pub contrast: Vec<String>,
    pub store: Option<String>,
    pub claude: Option<String>,
    pub budget: Option<String>,
    /// `--allow-host`: a host fetched although it resolves to a non-public address; the second half uses them.
    pub allow_hosts: Vec<String>,
    pub runner: Option<String>,
    pub dry_run: bool,
}

pub(super) enum Parsed {
    Run(Args),
    /// `--self-check`: no model, no store of the caller's.
    SelfCheck,
    /// The exit code of a call that ends here: help or a usage error.
    Exit(i32),
}

fn command() -> clap::Command {
    clap::Command::new(NAME)
        .about("answer a question from memory, then (by depth) check notes and the question against the web")
        .disable_version_flag(true)
        .infer_long_args(true)
        .arg(Arg::new("question"))
        .arg(
            Arg::new("depth")
                .long("depth")
                .value_parser(DEPTHS)
                .help("memory: only the memory; contrast: also 5 web pages; deep: 15 pages, papers asked for (default: the plugin option research_depth, else contrast)"),
        )
        .arg(
            Arg::new("contrast")
                .long("contrast")
                .num_args(1..)
                .action(ArgAction::Append)
                .value_name("NOTE")
                .help("knowledge notes to check against the web (replaces the choice of the memory step)"),
        )
        .arg(Arg::new("store").long("store").help("default: MEM_STORE, else the default store"))
        .arg(Arg::new("claude").long("claude"))
        .arg(
            Arg::new("budget")
                .long("budget")
                .allow_negative_numbers(true)
                .help("USD for the whole run (default: contrast 0.50, deep 2, memory 0.25)"),
        )
        .arg(
            Arg::new("allow_host")
                .long("allow-host")
                .action(ArgAction::Append)
                .value_name("HOST")
                .help("a host fetched although it resolves to a non-public address (a local test page)"),
        )
        .arg(
            Arg::new("runner")
                .long("runner")
                .value_parser(["claude", "codex"])
                .help("claude or codex; outranks MEM_RUNNER, the runner config file and the plugin option (default claude)"),
        )
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("say what would run; start and change nothing"),
        )
        .arg(
            Arg::new("self_check")
                .long("self-check")
                .action(ArgAction::SetTrue)
                .help("no model: prove the session limits and the checks"),
        )
}

/// `_default_depth`: the option the environment holds if it names a depth, else `contrast`.
fn default_depth(env: &Env) -> String {
    let nonempty = |name: &str| env.get(name).filter(|value| !value.is_empty());
    let option =
        nonempty("MEM_RESEARCH_DEPTH").or_else(|| nonempty("CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH"));
    option
        .filter(|option| DEPTHS.contains(option))
        .unwrap_or(DEFAULT_DEPTH)
        .to_owned()
}

/// `_default_claude`: `MEM_CLAUDE`, else `CLAUDE_CODE_EXECPATH`, else a `claude` on an absolute `PATH` entry.
fn default_claude(env: &Env) -> Option<String> {
    let nonempty = |name: &str| {
        env.get(name)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    nonempty("MEM_CLAUDE")
        .or_else(|| nonempty("CLAUDE_CODE_EXECPATH"))
        .or_else(|| executables::resolve("claude", Some(env.get_exact("PATH").unwrap_or("")), true))
}

fn read(found: &ArgMatches, env: &Env) -> Args {
    let one = |name: &str| found.get_one::<String>(name).cloned();
    let many = |name: &str| -> Vec<String> {
        found
            .get_many::<String>(name)
            .map(|each| each.cloned().collect())
            .unwrap_or_default()
    };
    Args {
        question: one("question"),
        depth: one("depth").unwrap_or_else(|| default_depth(env)),
        // `nargs="+"` without `append`: a later `--contrast` replaces the earlier one
        contrast: found
            .get_occurrences::<String>("contrast")
            .and_then(|mut each| each.next_back())
            .map(|values| values.cloned().collect())
            .unwrap_or_default(),
        store: one("store"),
        claude: one("claude").or_else(|| default_claude(env)),
        budget: one("budget"),
        allow_hosts: many("allow_host"),
        runner: one("runner"),
        dry_run: found.get_flag("dry_run"),
    }
}

/// What the argv asks for; help and usage errors end here with argparse's exit codes.
pub(super) fn parse(args: &[OsString], env: &Env) -> Parsed {
    let line = std::iter::once(OsString::from(NAME)).chain(args.iter().cloned());
    match command().try_get_matches_from(line) {
        Ok(found) if found.get_flag("self_check") => Parsed::SelfCheck,
        Ok(found) => Parsed::Run(read(&found, env)),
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
    use mem_core::config::Env;
    use std::ffi::OsString;

    fn argv(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    fn read(items: &[&str], env: &Env) -> super::Args {
        match parse(&argv(items), env) {
            Parsed::Run(args) => args,
            Parsed::Exit(code) => panic!("ended with {code}"),
            Parsed::SelfCheck => panic!("a self-check"),
        }
    }

    #[test]
    fn the_options_are_read_and_a_later_contrast_replaces_the_earlier() {
        let env = Env::from_pairs([("MEM_CLAUDE", "/c")]);
        let args = read(
            &[
                "what",
                "--contrast",
                "a",
                "b",
                "--contrast",
                "c",
                "--allow-host",
                "h",
                "--allow-host",
                "i",
                "--budget",
                "-1",
                "--dry-run",
            ],
            &env,
        );
        assert_eq!(args.question.as_deref(), Some("what"));
        assert_eq!(
            (args.contrast, args.allow_hosts),
            (vec!["c".to_owned()], vec!["h".to_owned(), "i".to_owned()])
        );
        assert_eq!(
            (args.budget.as_deref(), args.claude.as_deref(), args.dry_run),
            (Some("-1"), Some("/c"), true)
        );
    }

    #[test]
    fn the_depth_default_is_the_first_variable_that_is_set_and_only_if_it_names_a_depth() {
        let depth =
            |pairs: &[(&str, &str)]| read(&[], &Env::from_pairs(pairs.iter().copied())).depth;
        assert_eq!(depth(&[]), "contrast");
        assert_eq!(
            depth(&[("CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH", "deep")]),
            "deep"
        );
        assert_eq!(
            depth(&[
                ("MEM_RESEARCH_DEPTH", "memory"),
                ("CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH", "deep")
            ]),
            "memory"
        );
        // Python's `or`: a set but unusable first variable does not fall through to the second
        assert_eq!(
            depth(&[
                ("MEM_RESEARCH_DEPTH", "x"),
                ("CLAUDE_PLUGIN_OPTION_RESEARCH_DEPTH", "deep")
            ]),
            "contrast"
        );
        assert_eq!(
            read(&["--depth", "memory"], &Env::from_pairs([])).depth,
            "memory"
        );
    }

    #[test]
    fn a_wrong_form_ends_with_exit_2() {
        let env = Env::from_pairs([]);
        for case in [
            &["--bogus"][..],
            &["--depth", "x"],
            &["--runner", "other"],
            &["a", "b"],
        ] {
            assert!(
                matches!(parse(&argv(case), &env), Parsed::Exit(2)),
                "{case:?}"
            );
        }
    }

    #[test]
    fn self_check_is_its_own_form() {
        let env = Env::from_pairs([]);
        assert!(matches!(
            parse(&argv(&["--self-check"]), &env),
            Parsed::SelfCheck
        ));
    }
}
