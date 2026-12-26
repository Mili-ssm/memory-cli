//! `mem-auto --self-check`: no model. The option values, the lock, the folder mode and a run under its gates, in a
//! temporary folder. The environment is built here and passed on, never set in the process.

use super::cli::{Args, DEFAULT_BUDGET, DEFAULT_THRESHOLD, threshold_of};
use super::state::State;
use crate::driver::env::{self, check_env};
use crate::driver::start;
use crate::driver::{jobs, mem_child};
use mem_core::config::Env;
use mem_core::platform::{modes, text_mode};
use std::ffi::OsString;
use std::path::Path;

const DIR_MODE: u32 = 0o700;

type Check = Result<(), &'static str>;

fn holds(ok: bool, what: &'static str) -> Check {
    ok.then_some(()).ok_or(what)
}

fn values_hold() -> Check {
    holds(
        (start::setting_budget(Some("x"), DEFAULT_BUDGET) - DEFAULT_BUDGET).abs() < 1e-9
            && (start::setting_budget(Some("0.6"), DEFAULT_BUDGET) - 0.6).abs() < 1e-9,
        "the budget",
    )?;
    holds(
        threshold_of(Some("3")) == 3
            && threshold_of(Some("0")) == DEFAULT_THRESHOLD
            && threshold_of(None) == DEFAULT_THRESHOLD,
        "the threshold",
    )
}

fn env_of(vars: &std::collections::HashMap<String, String>) -> Env {
    Env::from_vars(
        cfg!(windows),
        vars.iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value))),
    )
}

/// A run that must write no status.
fn starts_nothing(env: &Env, store: &Path, threshold: &str) -> Check {
    let given = Args {
        claude: Some("/nonexistent".to_owned()),
        budget: Some(2.0),
        threshold: Some(threshold.to_owned()),
        ..Args::default()
    };
    let state = State::of(env, store).map_err(|_| "the state folder")?;
    let code = super::run::command(store, env, &given);
    let status = state.status().map_err(|_| "the status")?;
    holds(
        code == 0 && !status.iter().any(|(key, _)| key == "state"),
        "a run that must not start started",
    )
}

fn run_checks(env: &Env, tmp: &Path) -> Check {
    values_hold()?;
    let mut vars = check_env(env.vars().clone(), tmp);
    vars.remove(super::run::OPTION);
    let store = tmp.join("store");
    let exe = env::sibling_mem().ok_or("the mem binary beside this one")?;
    let child = env::child_env(vars.clone(), None);
    holds(mem_child::init_store(&exe, &store, &child), "mem init")?;
    let off = env_of(&vars);
    let state = State::of(&off, &store).map_err(|_| "the state folder")?;
    let held = jobs::take_lock(&state.dir)
        .map_err(|_| "the run lock")?
        .ok_or("the run lock")?;
    holds(
        matches!(jobs::take_lock(&state.dir), Ok(None)),
        "a second run takes the lock",
    )?;
    let lock_held =
        || mem_core::store_history::auto_state::run_lock_held(Some(&state.data), &store);
    holds(lock_held(), "the held lock is not seen")?;
    drop(held);
    holds(!lock_held(), "the released lock still looks held")?;
    holds(
        modes::has_mode(&state.dir, DIR_MODE).unwrap_or(false),
        "the mode of the state folder",
    )?;
    starts_nothing(&off, &store, "1")?;
    vars.insert(super::run::OPTION.to_owned(), "true".to_owned());
    let on = env_of(&vars);
    starts_nothing(&on, &store, "1000")?;
    let state = State::of(&on, &store).map_err(|_| "the state folder")?;
    holds(
        matches!(state.count_new(), Ok(0)),
        "the count of a new store",
    )
}

pub(super) fn answer(env: &Env) -> i32 {
    let outcome = tempfile::Builder::new()
        .prefix("mem-auto-check-")
        .tempdir()
        .map_err(|_| "a temporary folder")
        .and_then(|tmp| run_checks(env, tmp.path()));
    match outcome {
        Ok(()) => {
            text_mode::write_stdout("self-check passed\n");
            0
        }
        Err(what) => {
            text_mode::write_stderr(&format!("{}: self-check failed: {what}\n", super::NAME));
            1
        }
    }
}
