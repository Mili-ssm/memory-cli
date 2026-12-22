//! `due`, `status` and `ack`.

use super::cli::threshold_of;
use super::state::{State, get, held, marked, names};
use crate::driver::Step;
use crate::driver::jobs::{self, STALE_RUNNING_SECONDS};
use mem_core::config::Env;
use mem_core::platform::text_mode;
use mem_core::py::PyError;
use mem_core::py::json::value::PyValue;
use std::path::Path;

const OPTION_THRESHOLD: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CURATION_THRESHOLD";

fn say(text: &str) {
    text_mode::write_stdout(&format!("{text}\n"));
}

/// The exit code of a command: 0, or 1 with the failure on stderr (Python's traceback).
fn ended(outcome: Step<()>) -> i32 {
    match outcome {
        Ok(()) => 0,
        Err(error) => {
            text_mode::write_stderr(&format!("{}: {}\n", super::NAME, error.text()));
            1
        }
    }
}

pub(super) fn due(store: &Path, env: &Env, threshold: Option<&str>) -> i32 {
    ended(State::of(env, store).and_then(|state| report_due(&state, env, threshold)))
}

fn report_due(state: &State, env: &Env, threshold: Option<&str>) -> Step<()> {
    let threshold = threshold_of(
        threshold
            .filter(|text| !text.is_empty())
            .or_else(|| env.get_exact(OPTION_THRESHOLD)),
    );
    let status = state.status()?;
    let marks = marked(&status);
    let count = match state.count_new() {
        Ok(count) => count,
        Err(error) if error.name == "RuntimeError" => {
            say(&format!("would not start: {}", error.message));
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let held = held(&status);
    let why = if env.get_exact(super::run::OPTION) != Some("true") {
        "the option auto_curation is not exactly true".to_owned()
    } else if mem_core::store_history::auto_state::run_lock_held(Some(&state.data), &state.store) {
        "a run holds the lock".to_owned()
    } else if count < threshold && (marks.is_empty() || held) {
        format!("{count} is under the threshold")
    } else {
        String::new()
    };
    let mut retry = String::new();
    if !marks.is_empty() {
        retry = format!("; retry: {}", names(&marks));
        if held {
            retry.push_str(" (held until the next full run)");
        }
    }
    let verdict = if why.is_empty() {
        "would start".to_owned()
    } else {
        format!("would not start: {why}")
    };
    say(&format!(
        "new records since the last run or pass: {count}; threshold: {threshold}{retry}; {verdict}"
    ));
    Ok(())
}

pub(super) fn status(store: &Path, env: &Env) -> i32 {
    ended(State::of(env, store).and_then(|state| report_status(&state)))
}

/// `str(value)` of a status value that is shown.
fn shown(value: &PyValue) -> String {
    match value {
        PyValue::Str(text) => text.clone(),
        other => jobs::dumps(other),
    }
}

fn report_status(state: &State) -> Step<()> {
    let data = state.status()?;
    if data.is_empty() {
        say("no automatic run yet");
        return Ok(());
    }
    let now = jobs::now();
    let number = |key: &str| jobs::number(get(&data, key).filter(|value| value.truthy()));
    let mut found = get(&data, "state").map_or_else(|| "?".to_owned(), shown);
    if found == "running" && now - number("started").unwrap_or(0.0) > STALE_RUNNING_SECONDS {
        "failed (a run that did not finish)".clone_into(&mut found);
    }
    let started = jobs::stamp(number("started").unwrap_or(0.0))
        .ok_or_else(|| PyError::new("OverflowError", "timestamp out of range"))?;
    say(&format!(
        "last run: {started}, state {found}, cost {:.3} USD",
        number("cost").unwrap_or(0.0)
    ));
    if let Some(reason) = get(&data, "reason").filter(|value| value.truthy()) {
        say(&format!("reason: {}", shown(reason)));
    }
    let marks = marked(&data);
    if !marks.is_empty() {
        let when = if held(&data) {
            "held until the next full run"
        } else {
            "runs alone at the next trigger"
        };
        say(&format!("retry: {} ({when})", names(&marks)));
    }
    let log = get(&data, "log")
        .filter(|value| value.truthy())
        .map_or_else(|| "(none)".to_owned(), shown);
    say(&format!("log: {log}"));
    let failure = if jobs::failure(&data, now).is_some() {
        "yes (mem-auto ack clears it)"
    } else {
        "no"
    };
    say(&format!("unacknowledged failure: {failure}"));
    Ok(())
}

pub(super) fn ack(store: &Path, env: &Env) -> i32 {
    ended(State::of(env, store).and_then(|state| {
        state.status()?; // a status this build cannot hold is not written over
        jobs::ack_state(&state.dir, jobs::now())?;
        say("acknowledged: the failure line is cleared");
        Ok(())
    }))
}
