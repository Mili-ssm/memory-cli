//! `mem-corroborate digest` (`corroborate/cli.py::cmd_digest`, `corroborate/digest.py`): a writer session gives a
//! heading per topic and a line per lesson, the code checks them, a second session checks every line against its
//! claim, then the digest file and the step's state are written. No record is written: nothing to journal or undo.
//! A failure is a counted result with `stopped` set. `auto` calls [`digest_auto`].

mod pass;
mod sheet;

use super::NAME;
use crate::driver::{EXIT_USAGE, refuse};
use clap::{Arg, ArgAction, ArgMatches, value_parser};
use mem_core::config::{self, Env};
use mem_core::files::resolve;
use mem_core::platform::interrupt;
use mem_core::platform::text_mode::{write_stderr, write_stdout};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(super) use pass::{Params, digest_auto};

/// `DEFAULT_BUDGET`: USD per session.
const DEFAULT_BUDGET: f64 = 0.25;

/// The options as given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Args {
    claude: Option<OsString>,
    runner: Option<String>,
    budget: Option<String>,
    dry_run: bool,
    sheet: Option<OsString>,
}

pub(super) fn command() -> clap::Command {
    clap::Command::new("digest")
        .about("write the heading and the lines of the loaded lessons' digest, as the pass does")
        .arg(
            Arg::new("claude")
                .long("claude")
                .value_parser(value_parser!(OsString)),
        )
        .arg(
            Arg::new("runner")
                .long("runner")
                .value_parser(["claude", "codex"])
                .help("claude or codex; outranks MEM_RUNNER, the runner config file and the plugin option (default claude)"),
        )
        .arg(
            Arg::new("budget")
                .long("budget")
                .allow_negative_numbers(true)
                .help("USD per session (default 0.25)"),
        )
        .arg(
            Arg::new("dry_run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help("run both sessions; write no digest and save no state"),
        )
        .arg(
            Arg::new("sheet")
                .long("sheet")
                .value_parser(value_parser!(OsString))
                .help("write a Markdown table of every line judged and its outcome to this file"),
        )
}

impl Args {
    pub(super) fn of(found: &ArgMatches) -> Self {
        let text = |name: &str| found.get_one::<String>(name).cloned();
        let path = |name: &str| found.get_one::<OsString>(name).cloned();
        Self {
            claude: path("claude"),
            runner: text("runner"),
            budget: text("budget"),
            dry_run: found.get_flag("dry_run"),
            sheet: path("sheet"),
        }
    }
}

/// `jobs.budget_of`: a finite number above 0, else the default.
fn budget_of(given: Option<&str>) -> f64 {
    given
        .and_then(|text| text.trim().parse::<f64>().ok())
        .filter(|number| number.is_finite() && *number > 0.0)
        .unwrap_or(DEFAULT_BUDGET)
}

/// `jobs.repo_above`: the nearest folder, `folder` or an ancestor, that holds an entry named `.git`.
fn repo_above(folder: &Path) -> Option<&Path> {
    folder
        .ancestors()
        .find(|each| each.join(".git").symlink_metadata().is_ok())
}

/// The sheet's path, or the refusal: a sheet holds memory text and must not lie in a repository.
fn sheet_of(given: Option<&OsString>, env: &Env) -> Result<Option<PathBuf>, String> {
    let Some(given) = given.filter(|given| !given.is_empty()) else {
        return Ok(None);
    };
    let sheet = match given.to_str() {
        Some(text) => config::expand_user(text, env)
            .map_err(|_| format!("--sheet {text}: that user's home is not known"))?,
        None => PathBuf::from(given),
    };
    let real = resolve(&sheet);
    match real.parent().and_then(repo_above) {
        Some(repo) => Err(format!(
            "--sheet is inside a repository ({}); the sheet holds memory text",
            repo.display()
        )),
        None => Ok(Some(sheet)),
    }
}

/// `cmd_digest`: the result as one JSON line; exit 1 when the step stopped early.
pub(super) fn command_run(args: &Args, folder: &Path, env: &Env) -> i32 {
    let sheet = match sheet_of(args.sheet.as_ref(), env) {
        Ok(sheet) => sheet,
        Err(message) => {
            write_stderr(&format!("{NAME}: {message}\n"));
            return EXIT_USAGE;
        }
    };
    interrupt::install();
    let params = Params {
        claude: args
            .claude
            .as_ref()
            .map(|c| c.to_string_lossy().into_owned()),
        runner: args.runner.clone(),
        budget: budget_of(args.budget.as_deref()),
        apply: !args.dry_run,
        sheet,
    };
    let result = digest_auto(&params, folder, env);
    if let Some(signal) = interrupt::requested() {
        refuse(NAME, &format!("interrupted by {}", interrupt::name(signal)));
        return interrupt::exit_code(signal);
    }
    let result = match result {
        Ok(result) => result,
        Err(error) => return refuse(NAME, &format!("{}: {}", error.name, error.message)),
    };
    write_stdout(&format!("{}\n", result.to_json()));
    i32::from(result.stopped.is_some())
}

#[cfg(test)]
mod tests;
