//! The phases of a run in order (`curate`, `integrate`, `split`) and what each adds to the run's account.

use super::state::{State, failed};
use crate::driver::jobs;
use crate::driver::mem_child::history_commit;
use crate::driver::session::{EPSILON, answer_text};
use crate::driver::{Step, integrate, split, synthesize};
use mem_core::config::Env;
use mem_core::headless::NO_COST;
use mem_core::platform::interrupt;
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError};
use mem_core::synthesize::topics::{TopicRow, topics_without_synthesis};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Phase {
    Curate,
    Integrate,
    Split,
}

impl Phase {
    /// The phases in run order.
    pub(super) const ALL: [Self; 3] = [Self::Curate, Self::Integrate, Self::Split];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Curate => "curate",
            Self::Integrate => "integrate",
            Self::Split => "split",
        }
    }
}

/// `acct`: filled as work finishes, so an error later still leaves what was spent.
#[derive(Debug, Default)]
pub(super) struct Account {
    pub cost: f64,
    pub failures: Vec<String>,
    /// The log of the run; none before the run started.
    pub log: Option<String>,
    /// A stopping failure: no further phase starts.
    pub stop: bool,
    pub retry: BTreeSet<Phase>,
    pub retry_only: bool,
    /// The count window a retry-only run keeps.
    pub window: Option<PyValue>,
}

/// What every phase of a run is given (`RunContext`).
pub(super) struct Run<'a> {
    pub state: &'a State,
    pub env: &'a Env,
    pub claude: &'a str,
    pub budget: f64,
    pub root: &'a Path,
}

impl Run<'_> {
    fn log(&self, text: &str) -> Step<()> {
        jobs::append_log(self.root, text)
    }
}

/// `KeyboardInterrupt` when an interrupt is pending.
fn uninterrupted() -> Step<()> {
    interrupt::check().map_err(|error| PyError::new("KeyboardInterrupt", error.to_string()))
}

/// The phases named (all by default), in order. A stopping failure ends the run, and each phase left unstarted is
/// marked for retry.
pub(super) fn run_steps(
    run: &Run,
    account: &mut Account,
    only: Option<&BTreeSet<Phase>>,
) -> Step<()> {
    let pending: Vec<Phase> = Phase::ALL
        .into_iter()
        .filter(|phase| only.is_none_or(|names| names.contains(phase)))
        .collect();
    for (index, phase) in pending.iter().enumerate() {
        uninterrupted()?;
        match phase {
            Phase::Curate => curate(run, account)?,
            Phase::Integrate => integrate_phase(run, account)?,
            Phase::Split => split_phase(run, account)?,
        }
        uninterrupted()?;
        if account.stop {
            account.retry.extend(&pending[index + 1..]);
            break;
        }
    }
    Ok(())
}

/// The curator, then the synthesis of the topics due. A session without a cost report stops the run.
fn curate(run: &Run, account: &mut Account) -> Step<()> {
    let sessions =
        synthesize::for_auto::Sessions::of(run.env, &run.state.store, run.claude, run.root)?;
    let log = |text: &str| run.log(text);
    history_commit(&run.state.mem(), "mem-auto: before curation", &log)?;
    let done = sessions.curator(run.budget)?;
    account.cost += done.cost;
    let answer: String = py::squash(answer_text(&done.answer, "split")?)
        .chars()
        .take(300)
        .collect();
    run.log(&format!(
        "curator: has_result={} error={} cost={:.3} answer={answer}",
        crate::driver::session::python_bool(done.has_result),
        crate::driver::session::python_bool(done.error),
        done.cost,
    ))?;
    history_commit(&run.state.mem(), "mem-auto: after curation", &log)?;
    if !done.has_result || !done.cost_known {
        // unknown spend: the budget left cannot be computed
        account.failures.push(NO_COST.to_owned());
        account.stop = true;
        return Ok(());
    }
    if done.error {
        account.failures.push("curator session failed".to_owned());
    }
    synthesize_due(run, account, &sessions)
}

/// The store topics due, within the budget left; whatever finished is counted.
fn synthesize_due(
    run: &Run,
    account: &mut Account,
    sessions: &synthesize::for_auto::Sessions,
) -> Step<()> {
    let found = run.state.mem().call(&["curate", "--notes"])?;
    if found.code != 0 {
        return Err(failed("mem curate --notes", &found.stderr));
    }
    let topics = topics_without_synthesis(&found.stdout);
    let shown: Vec<String> = topics.iter().map(|topic| py::repr(topic)).collect();
    run.log(&format!("topics due: [{}]", shown.join(", ")))?;
    if topics.is_empty() {
        return Ok(());
    }
    let mut rows: Vec<TopicRow> = Vec::new();
    let out = |text: &str| run.log(&format!("synthesize: {text}"));
    let left = (run.budget - account.cost).max(0.0);
    let done = sessions.topics(&run.root.join("synthesize"), &topics, left, &out, &mut rows);
    for row in &rows {
        account.cost += row.cost;
        account.stop = account.stop || row.status.contains(NO_COST);
        // "ok, references not added: ..." is a written synthesis
        let head = row.status.split(',').next().unwrap_or_default();
        if !["ok", "not started: budget", "not started: unknown spend"].contains(&head) {
            account
                .failures
                .push(format!("topic {}: {}", row.topic, row.status));
        }
    }
    done
}

/// A phase that spent more than the budget it was given: logged; the caller stops the run and keeps its mark.
fn overspent(run: &Run, cost: f64, remaining: f64, phase: Phase) -> Step<bool> {
    let over = cost > remaining + EPSILON;
    if over {
        run.log(&format!(
            "{}: spent more than the budget it was given",
            phase.name()
        ))?;
    }
    Ok(over)
}

/// The mark on disk before a phase starts: a killed run leaves it.
fn mark_on_disk(run: &Run, account: &Account) -> Step<()> {
    let mut names: Vec<&str> = account.retry.iter().map(|phase| phase.name()).collect();
    names.sort_unstable();
    let names = names
        .into_iter()
        .map(|name| PyValue::Str(name.to_owned()))
        .collect();
    run.state.save(vec![("retry", PyValue::List(names))])
}

/// Joins loose notes to their syntheses with the budget left. No budget left is no start: the phase stays marked
/// without a failure. A failure, or a halt on spend or on an unsettled intent, stops the run.
fn integrate_phase(run: &Run, account: &mut Account) -> Step<()> {
    let remaining = run.budget - account.cost;
    account.retry.insert(Phase::Integrate);
    if remaining <= EPSILON {
        return run.log("integrate: not started: budget");
    }
    mark_on_disk(run, account)?;
    let done = integrate::run_locked(&run.state.store, run.env, run.claude, remaining)?;
    account.cost += done.cost;
    account.failures.extend(
        done.failures
            .iter()
            .map(|text| format!("integrate: {text}")),
    );
    for (group, handles) in &done.groups {
        run.log(&format!(
            "integrate: group {group} ({}); undo: mem-integrate --undo {}",
            handles.join(", "),
            done.run_id
        ))?;
    }
    run.log(&format!(
        "integrate: cost={:.3} failures={}",
        done.cost,
        done.failures.len()
    ))?;
    let over = overspent(run, done.cost, remaining, Phase::Integrate)?;
    let bad = over || !done.failures.is_empty();
    if !bad {
        account.retry.remove(&Phase::Integrate);
    }
    account.stop = account.stop || bad || done.halted;
    Ok(())
}

/// At most one verified split with the budget left, under the rules of the integration. No candidate, ambiguous
/// candidates only and a checker abstention are clean completions.
fn split_phase(run: &Run, account: &mut Account) -> Step<()> {
    let remaining = run.budget - account.cost;
    account.retry.insert(Phase::Split);
    if remaining <= EPSILON {
        return run.log("split: not started: budget");
    }
    mark_on_disk(run, account)?;
    let result = split::run_locked(&run.state.store, run.env, run.claude, remaining)?;
    account.cost += result.cost;
    account
        .failures
        .extend(result.failures.iter().map(|text| format!("split: {text}")));
    if let Some(group) = &result.group {
        let undo = result.undo.as_deref().unwrap_or_default();
        run.log(&format!("split: group {group}; undo: {undo}"))?;
    }
    run.log(&format!(
        "split: cost={:.3} failures={}",
        result.cost,
        result.failures.len()
    ))?;
    if !result.failures.is_empty()
        || !result.cost_known
        || overspent(run, result.cost, remaining, Phase::Split)?
    {
        account.stop = true; // the mark stays
    } else {
        account.retry.remove(&Phase::Split);
    }
    Ok(())
}
