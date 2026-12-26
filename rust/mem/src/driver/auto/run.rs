//! `mem-auto run`: the run lock, the gates, the status before the first phase and the one at the end.

use super::cli::{Args, DEFAULT_BUDGET, threshold_of};
use super::phases::{self, Account, Phase, Run};
use super::state::{State, Status, get, held, marked, names, window_start};
use crate::driver::Step;
use crate::driver::jobs::{self, truncate_failure};
use crate::driver::start;
use mem_core::config::Env;
use mem_core::platform::text_mode::write_stderr;
use mem_core::platform::{executables, interrupt, text_mode};
use mem_core::py::PyError;
use mem_core::py::json::value::PyValue;
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(super) const OPTION: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION";
const BUDGET_OPTION: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION_BUDGET";
const THRESHOLD_OPTION: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION_THRESHOLD";
const OVER: f64 = 1e-9;

/// `cmd_run`: 0 whatever the run did (its status says it), or 128 plus the signal of an interrupt.
pub(super) fn command(store: &Path, env: &Env, given: &Args) -> i32 {
    let claude = claude_of(given, env);
    // left over from the session that started this process
    let mut vars: HashMap<String, String> = env.vars().clone();
    crate::driver::env::without_session_vars(&mut vars);
    let env = Env::from_vars(
        cfg!(windows),
        vars.into_iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value))),
    );
    interrupt::install();
    let done = locked(store, &env, claude.as_deref(), given);
    if let Some(signal) = interrupt::requested() {
        text_mode::write_stderr(&format!(
            "{}: interrupted by {}\n",
            super::NAME,
            interrupt::name(signal)
        ));
        return interrupt::exit_code(signal);
    }
    match done {
        Ok(()) => 0,
        Err(error) => {
            text_mode::write_stderr(&format!("{}: {}\n", super::NAME, error.text()));
            1
        }
    }
}

/// `--claude`, else `CLAUDE_CODE_EXECPATH`, else the `claude` on the `PATH`; `None` when there is none.
fn claude_of(given: &Args, env: &Env) -> Option<String> {
    given
        .claude
        .clone()
        .or_else(|| {
            env.get("CLAUDE_CODE_EXECPATH")
                .filter(|path| !path.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| executables::resolve("claude", Some(env.get_exact("PATH").unwrap_or("")), true))
        .filter(|claude| !claude.is_empty())
}

/// The run under the store's run lock; a busy lock means a run is going.
fn locked(store: &Path, env: &Env, claude: Option<&str>, given: &Args) -> Step<()> {
    let state = State::of(env, store)?;
    let Some(lock) = jobs::take_lock(&state.dir)? else {
        return Ok(());
    };
    let mut account = Account::default();
    // anything after the lock ends as a `failed` status; a killed run is the stale case
    if let Err(error) = execute(&state, env, claude, given, &mut account)
        && interrupt::requested().is_none()
    {
        account.failures.push(truncate_failure(&format!(
            "{}: {}",
            error.name, error.message
        )));
        // a status that cannot be written leaves stderr as the only place for the reason
        if let Err(unsaved) = finish(&state, &account) {
            write_stderr(&format!("mem-auto: {}\n", unsaved.message));
        }
    }
    drop(lock);
    Ok(())
}

/// `_gates`: the run budget and the phases to run (`None`: all of them) when the option is on and a run is due.
type Gate = Option<(f64, Option<BTreeSet<Phase>>)>;

fn gates(state: &State, env: &Env, given: &Args) -> Step<Gate> {
    if env.get_exact(OPTION) != Some("true") {
        return Ok(None);
    }
    let option = |name: &str| env.get_exact(name);
    let budget = given
        .budget
        .unwrap_or_else(|| start::setting_budget(option(BUDGET_OPTION), DEFAULT_BUDGET));
    let threshold = threshold_of(
        given
            .threshold
            .as_deref()
            .or_else(|| option(THRESHOLD_OPTION)),
    );
    if state.count_new()? >= threshold {
        return Ok(Some((budget, None)));
    }
    let status = state.status()?;
    let marks = marked(&status);
    Ok((!marks.is_empty() && !held(&status)).then_some((budget, Some(marks))))
}

/// `_start`: the run folder, and the status `running`. A full run clears the count window (a killed one counts from
/// its start); a retry-only run keeps it, so its own start and end do not move the count.
fn start(state: &State, account: &mut Account, full: bool) -> Step<PathBuf> {
    let now = jobs::now();
    let previous = state.status()?;
    let probe: Status = ["state", "started", "log"]
        .into_iter()
        .filter_map(|key| get(&previous, key).map(|value| (key.to_owned(), value.clone())))
        .collect();
    let unfinished = jobs::failure(&probe, now);
    let root = state.open_run(now)?;
    let log = root.join("log.txt").to_string_lossy().into_owned();
    account.log = Some(log.clone());
    let mut changes = vec![
        ("state", PyValue::Str("running".to_owned())),
        ("started", PyValue::Float(now)),
        ("finished", PyValue::Null),
        ("cost", PyValue::Float(0.0)),
        ("reason", PyValue::Str(String::new())),
        ("log", PyValue::Str(log)),
    ];
    if full {
        changes.push(("window", PyValue::Null));
        changes.push(("retry_held", PyValue::Bool(false)));
    }
    // a killed run leaves a `running` behind: its failure is kept here
    if let Some(unfinished) = unfinished
        && !get(&previous, "failure").is_some_and(PyValue::truthy)
    {
        changes.push(("failure", unfinished));
    }
    state.save(changes)?;
    Ok(root)
}

fn execute(
    state: &State,
    env: &Env,
    claude: Option<&str>,
    given: &Args,
    account: &mut Account,
) -> Step<()> {
    let Some((budget, only)) = gates(state, env, given)? else {
        return Ok(());
    };
    let status = state.status()?;
    account.retry = marked(&status);
    account.window = only
        .is_some()
        .then(|| window_start(&status).cloned())
        .flatten();
    account.retry_only = only.is_some();
    let root = start(state, account, only.is_none())?;
    let phases = only.as_ref().map_or_else(|| "all".to_owned(), names);
    jobs::append_log(
        &root,
        &format!("start: budget {budget:.2}, phases: {phases}"),
    )?;
    match claude {
        None => account
            .failures
            .push("no claude binary (--claude, CLAUDE_CODE_EXECPATH or PATH)".to_owned()),
        Some(claude) => phases::run_steps(
            &Run {
                state,
                env,
                claude,
                budget,
                root: &root,
            },
            account,
            only.as_ref(),
        )?,
    }
    interrupt::check().map_err(|error| PyError::new("KeyboardInterrupt", error.to_string()))?;
    if account.cost > budget + OVER {
        account.failures.push(format!(
            "cost {:.2} USD is over the budget {budget:.2}",
            account.cost
        ));
    }
    finish(state, account)
}

/// `_finish`: the end status, written while the lock is still held.
fn finish(state: &State, account: &Account) -> Step<()> {
    let finished = jobs::now();
    let reason = account.failures.join("; ");
    let failure = |log: &str| {
        PyValue::Dict(vec![
            ("at".to_owned(), PyValue::Float(finished)),
            ("reason".to_owned(), PyValue::Str(reason.clone())),
            ("log".to_owned(), PyValue::Str(log.to_owned())),
        ])
    };
    let failed = !account.failures.is_empty();
    // the run never started (the count failed): the count window must not move
    let Some(log) = &account.log else {
        return if failed {
            state.save(vec![("failure", failure(""))])
        } else {
            Ok(())
        };
    };
    let mut retry: Vec<&str> = account.retry.iter().map(|phase| phase.name()).collect();
    retry.sort_unstable();
    let mut changes = vec![
        (
            "state",
            PyValue::Str(if failed { "failed" } else { "ok" }.to_owned()),
        ),
        ("finished", PyValue::Float(finished)),
        ("cost", PyValue::Float(account.cost)),
        ("reason", PyValue::Str(reason.clone())),
        (
            "retry",
            PyValue::List(
                retry
                    .into_iter()
                    .map(|name| PyValue::Str(name.to_owned()))
                    .collect(),
            ),
        ),
        ("retry_held", PyValue::Bool(account.retry_only && failed)),
        (
            "window",
            account.window.clone().unwrap_or(PyValue::Float(finished)),
        ),
    ];
    if failed {
        changes.push(("failure", failure(log)));
    }
    state.save(changes)
}
