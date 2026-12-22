//! `mem-corroborate reword` (`corroborate/reword.py`, `cli.py::cmd_reword`): a new short form for the loaded lessons
//! that got worse. [`auto::reword_auto`] is the pass, which `auto` will call too.

pub mod auto;
mod edit;

use super::fill::{Host, Tool, budget_of, claude_of, complain, expanded, say, stopped};
use crate::driver::env;
use auto::Options;
use mem_core::config::Env;
use mem_core::files::resolve;
use mem_core::platform::interrupt;
use mem_core::py::{self, json::Mode};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The argv of `reword`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    pub claude: Option<String>,
    pub runner: Option<String>,
    pub budget: Option<String>,
    pub every: bool,
    pub limit: Option<String>,
    pub dry_run: bool,
    pub sheet: Option<OsString>,
}

/// The `reword` subcommand.
pub(super) fn subcommand() -> clap::Command {
    let value = |name: &'static str| {
        clap::Arg::new(name)
            .long(name)
            .value_parser(clap::value_parser!(String))
            .allow_hyphen_values(true)
    };
    let switch = |name: &'static str| {
        clap::Arg::new(name)
            .long(name)
            .action(clap::ArgAction::SetTrue)
    };
    clap::Command::new("reword")
        .about("write a new short form for loaded lessons that got worse, as the pass does")
        .infer_long_args(true)
        .args_override_self(true)
        .arg(value("claude"))
        .arg(value("runner").value_parser(["claude", "codex"]))
        .arg(value("budget"))
        .arg(switch("every"))
        .arg(value("limit"))
        .arg(switch("dry-run"))
        .arg(value("sheet").value_parser(clap::value_parser!(OsString)))
}

pub(super) fn args_of(found: &clap::ArgMatches) -> Args {
    let text = |name: &str| found.get_one::<String>(name).cloned();
    Args {
        claude: text("claude"),
        runner: text("runner"),
        budget: text("budget"),
        every: found.get_flag("every"),
        limit: text("limit"),
        dry_run: found.get_flag("dry-run"),
        sheet: found
            .get_one::<OsString>("sheet")
            .filter(|value| !value.is_empty())
            .cloned(),
    }
}

/// `--limit` as `int()` reads it; a value past `i64` is its nearest end.
fn limit_of(value: Option<&str>) -> Option<i64> {
    let Some(text) = value else {
        return Some(Options::default().limit);
    };
    let past = |n: i128| if n < 0 { i64::MIN } else { i64::MAX };
    py::int::int(text).map(|n| i64::try_from(n).unwrap_or_else(|_| past(n)))
}

/// The sheet's path, or why it may not be written there: it holds memory text.
fn sheet_of(sheet: Option<&OsString>, env: &Env) -> Result<Option<PathBuf>, String> {
    let Some(path) = sheet.map(|raw| expanded(raw, env)) else {
        return Ok(None);
    };
    let resolved = resolve(&path);
    let folder = resolved.parent().unwrap_or(&resolved);
    let repo = folder
        .ancestors()
        .find(|above| above.join(".git").symlink_metadata().is_ok());
    match repo {
        Some(repo) => Err(format!(
            "--sheet is inside a repository ({}); the sheet holds memory text",
            repo.display()
        )),
        None => Ok(Some(path)),
    }
}

/// `mem-corroborate reword`.
pub(super) fn command(args: &Args, env: &Env, cdir: &Path) -> i32 {
    let Some(limit) = limit_of(args.limit.as_deref()) else {
        let given = args.limit.as_deref().unwrap_or_default();
        return complain(2, &format!("--limit: invalid int value: {given:?}"));
    };
    if args.every && !args.dry_run {
        return complain(
            2,
            "--every goes with --dry-run: it takes lessons that did not get worse, for a trial on a copy",
        );
    }
    let sheet = match sheet_of(args.sheet.as_ref(), env) {
        Ok(sheet) => sheet,
        Err(why) => return complain(2, &why),
    };
    let Some(mut process) = env::process_vars() else {
        return complain(2, "an environment variable is not text");
    };
    if let Some(runner) = &args.runner {
        process.insert("MEM_RUNNER".to_owned(), runner.clone());
    }
    let host = Host {
        env,
        process: &process,
        cdir,
    };
    interrupt::install();
    let Some(tool) = Tool::of(&host) else {
        return complain(1, "reword failed: this installation has no usable `mem`");
    };
    let options = Options {
        every: args.every,
        apply: !args.dry_run,
        sheet,
        limit,
    };
    let claude = claude_of(args.claude.as_deref(), env);
    let budget = budget_of(args.budget.as_deref());
    match auto::reword_auto(&host, &tool, claude.as_deref(), budget, &options) {
        Ok(report) => {
            say(&report.value().dumps(Mode::Ascii));
            i32::from(report.stopped.is_some())
        }
        Err(error) => stopped("reword failed", &error),
    }
}

#[cfg(test)]
mod tests {
    use super::{args_of, limit_of, subcommand};

    #[test]
    fn the_options_are_read_and_a_limit_is_an_int() {
        let found = subcommand()
            .try_get_matches_from(["reword", "--every", "--dry", "--limit", "-1", "--sheet", ""])
            .expect("read");
        let args = args_of(&found);
        assert!(args.every && args.dry_run && args.sheet.is_none());
        assert_eq!(limit_of(args.limit.as_deref()), Some(-1));
        assert_eq!(limit_of(None), Some(30));
        assert_eq!(limit_of(Some(" 1_000 ")), Some(1000));
        for refused in ["2.5", "1__0", "_1", "1_", ""] {
            assert_eq!(limit_of(Some(refused)), None, "{refused}");
        }
        assert_eq!(limit_of(Some("99999999999999999999")), Some(i64::MAX));
    }
}
