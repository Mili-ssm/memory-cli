//! `mem-corroborate auto` (`corroborate/cli.py::cmd_auto`): what a hook starts. With the plugin option
//! `auto_capture` exactly `true`, one run of the pass, then the passes over the lessons that load as rules (fill;
//! reword and digest when their options ask). It never prints and each pass fails on its own: the next one still
//! runs. An interrupt stops the passes that are left and the exit code is 128 plus the signal.

use super::digest::{self, digest_auto};
use super::fill::auto::fill_auto;
use super::fill::{Host, Tool};
use super::reword::auto::{Options, reword_auto};
use super::run;
use super::shared::DEFAULT_BUDGET;
use crate::driver::Step;
use crate::driver::env;
use crate::driver::run as kit;
use crate::driver::start;
use mem_core::config::Env;
use mem_core::platform::interrupt;
use mem_core::py::json::value::PyValue;
use mem_core::usage;
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

const OPTION: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE";
const BUDGET_OPTION: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE_BUDGET";

/// The argv of `auto`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Args {
    pub claude: Option<String>,
    pub runner: Option<String>,
}

pub(super) fn subcommand() -> clap::Command {
    let value = |name: &'static str| clap::Arg::new(name).long(name).allow_hyphen_values(true);
    clap::Command::new("auto")
        .about("what a hook starts: one run when the option is on; silent")
        .infer_long_args(true)
        .args_override_self(true)
        .arg(value("claude"))
        .arg(value("runner").value_parser(["claude", "codex"]))
}

pub(super) fn args_of(found: &clap::ArgMatches) -> Args {
    let text = |name: &str| found.get_one::<String>(name).cloned();
    Args {
        claude: text("claude"),
        runner: text("runner"),
    }
}

/// What the passes share. `claude` is resolved once; `process` holds the pinned `--runner`.
struct Start<'a> {
    env: &'a Env,
    process: HashMap<String, String>,
    cdir: &'a Path,
    claude: Option<String>,
    runner: Option<String>,
    budget: f64,
}

/// `cmd_auto`: the exit code. Nothing is made and nothing runs without the option.
pub(super) fn command(args: &Args, env: &Env, cdir: &Path) -> i32 {
    if env.get_exact(OPTION) != Some("true") {
        return 0;
    }
    let Some(mut process) = env::process_vars() else {
        return 0;
    };
    if let Some(runner) = &args.runner {
        process.insert("MEM_RUNNER".to_owned(), runner.clone());
    }
    let start = Start {
        env,
        process,
        cdir,
        claude: start::claude_of(args.claude.as_deref(), env),
        runner: args.runner.clone(),
        budget: start::setting_budget(env.get_exact(BUDGET_OPTION), DEFAULT_BUDGET),
    };
    interrupt::install();
    run::execute(
        cdir,
        env,
        start.process.clone(),
        start.claude.clone().unwrap_or_default(),
        start.budget,
    );
    loaded_rules_passes(&start);
    interrupt::requested().map_or(0, interrupt::exit_code)
}

/// The passes over the lessons that load as rules, unless the loaded rules are off.
fn loaded_rules_passes(start: &Start<'_>) {
    let env = start.env;
    if env.get_exact("CLAUDE_PLUGIN_OPTION_LOADED_RULES") == Some("false")
        || env.get_exact("MEM_LOADED_RULES") == Some("off")
    {
        return;
    }
    let host = Host {
        env,
        process: &start.process,
        cdir: start.cdir,
    };
    // fill and reword edit records through `mem`; the digest does not
    let tool = Tool::of(&host);
    let claude = start.claude.as_deref();
    logged(start.cdir, "fill", || match &tool {
        Some(tool) => fill_auto(&host, tool, claude, start.budget).map(|report| report.value()),
        None => Ok(no_mem()),
    });
    if env.get_exact("CLAUDE_PLUGIN_OPTION_AUTO_REWORD") == Some("true") {
        logged(start.cdir, "reword", || match &tool {
            Some(tool) => reword_auto(&host, tool, claude, start.budget, &Options::default())
                .map(|report| report.value()),
            None => Ok(no_mem()),
        });
    }
    if env.get_exact("CLAUDE_PLUGIN_OPTION_RULES_LAYOUT") == Some("digest") {
        logged(start.cdir, "digest", || {
            let params = digest::Params {
                claude: start.claude.clone(),
                runner: start.runner.clone(),
                budget: start.budget,
                apply: true,
                sheet: None,
            };
            digest_auto(&params, start.cdir, env).map(|outcome| outcome.value())
        });
    }
}

/// The result of a pass that cannot edit records: a broken installation shows in the log.
fn no_mem() -> PyValue {
    stopped("cannot find the mem binary beside this one".to_owned())
}

/// The result of a pass that did not run to its end.
fn stopped(why: String) -> PyValue {
    PyValue::Dict(vec![("stopped".to_owned(), PyValue::Str(why))])
}

/// `_logged_pass`: runs a pass and appends its result, or why it failed, and its duration to the log. None starts once an interrupt is pending.
fn logged(cdir: &Path, key: &str, pass: impl FnOnce() -> Step<PyValue>) {
    if interrupt::requested().is_some() {
        return;
    }
    let began = Instant::now();
    let stamp = usage::utc_now().replace('Z', "+00:00");
    let result = match pass() {
        Ok(result) => result,
        Err(_) if interrupt::requested().is_some() => return,
        Err(error) => stopped(format!("the pass failed: {}", error.text())),
    };
    let ms = i128::try_from(began.elapsed().as_millis()).unwrap_or(i128::MAX);
    let line = [
        ("t".to_owned(), PyValue::Str(stamp)),
        (key.to_owned(), result),
        ("ms".to_owned(), PyValue::Int(ms)),
    ];
    // a log that cannot be written is no reason to speak or to stop the next pass
    let _ = kit::append_json_line(cdir, &PyValue::Dict(line.into()));
}

#[cfg(test)]
mod tests {
    use super::logged;
    use mem_core::py::PyError;

    #[test]
    fn a_pass_that_fails_leaves_a_line_with_the_reason() {
        let temp = tempfile::tempdir().unwrap();
        logged(temp.path(), "fill", || {
            Err(PyError::value("no room left").into())
        });
        let log = std::fs::read_to_string(temp.path().join("log.jsonl")).unwrap();
        assert!(
            log.contains("the pass failed: ValueError: no room left"),
            "{log}"
        );
    }
}
