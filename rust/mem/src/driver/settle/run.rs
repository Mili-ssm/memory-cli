//! `mem-settle run` (`cmd_run` and what it calls): the run lock, the gates, the run folder, the pairs, one Haiku
//! session, the apply, the end status. Every write follows Python's order. Anything after the lock that fails is
//! recorded as a `failed` status with Python's `Class: message` text, as `cmd_run` does.

use super::plan::RunPlan;
use super::verdicts;
use crate::driver::jobs::{self, truncate_failure};
use crate::driver::mem_child::{Mem, problem};
use crate::driver::paths::{make_private_dir, permission_rule};
use crate::driver::run as kit;
use crate::driver::session::{self, answer_line, python_bool};
use crate::driver::start;
use crate::driver::{Step, codex, os};
use mem_core::headless::{self, Session};
use mem_core::platform::interrupt;
use mem_core::platform::text_mode;
use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::py::json::value::{PyValue, parse_value_wide};
use mem_core::py::{self, PyError};
use mem_core::runner::{self, Runner};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FAILURE_WAIT: f64 = 30.0;
/// `CODEX_ADDENDUM`: Codex reads the `merge` row literally, so its brief says when a pair is no merge (ADR 0037).
const ADDENDUM: &str = "Codex rule for the `merge` decision: if one claim states anything the other lacks (a detail, a condition, a workaround), the pair is not a merge: choose `nothing`, plus any qualifier it added.";
const SESSION_TIMEOUT: Duration = Duration::from_secs(600);

/// What a run spent and found, filled as it goes, so an error later still leaves what was spent.
#[derive(Default)]
struct Outcome {
    cost: f64,
    tokens: i64,
    runner: String,
    failures: Vec<String>,
    pairs: usize,
    summary: String,
    log_file: Option<PathBuf>,
}

/// One started run: its folder, and what it needs to talk to `mem`.
struct Job<'a> {
    plan: &'a RunPlan,
    root: PathBuf,
}

fn text(value: impl Into<String>) -> PyValue {
    PyValue::Str(value.into())
}

impl Job<'_> {
    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn runner(&self) -> Runner {
        self.plan.runner.clone().unwrap_or(Runner::Claude)
    }

    /// `Job.log`.
    fn log(&self, line: &str) -> Step<()> {
        kit::append_log(&self.root, line)
    }

    fn mem(&self) -> Mem<'_> {
        Mem {
            exe: &self.plan.mem,
            store: &self.plan.store,
            env: &self.plan.child_env,
        }
    }
}

/// `_pending_pairs`: the look-alike pairs, or `None` with the failure recorded.
fn pending_pairs(job: &Job, out: &mut Outcome) -> Step<Option<Vec<PyValue>>> {
    let found = job.mem().call(&["settle", "pending", "--json"])?;
    if found.code != 0 {
        out.failures.push(problem(&found, "mem settle pending"));
        return Ok(None);
    }
    if let Ok(Some(PyValue::List(pairs))) = parse_value_wide(&found.stdout) {
        return Ok(Some(pairs));
    }
    out.failures
        .push("mem settle pending gave no JSON list".to_owned());
    Ok(None)
}

pub(super) fn session_for(plan: &RunPlan, work: &Path, brief: &str, settings: &Path) -> Session {
    let rule = |tool: &str| permission_rule(tool, work);
    Session {
        claude: plan.claude.clone().unwrap_or_default(),
        prompt: brief.to_owned(),
        model: "haiku".to_owned(),
        settings: settings.to_owned(),
        effort: Some("medium".to_owned()),
        plugin_dir: None,
        tools: None,
        allowed: vec![rule("Read"), rule("Write"), rule("Edit")],
        disallowed: ["Bash", "WebSearch", "WebFetch"]
            .map(str::to_owned)
            .to_vec(),
        max_budget: Some(plan.budget),
        agent: None,
    }
}

/// The Claude session of `_ask_model` and the checks after it; false (a failure recorded) when it gave no result.
fn claude_session(
    job: &Job,
    out: &mut Outcome,
    work: &Path,
    brief: &str,
    settings: &Path,
    log: &Path,
) -> Step<bool> {
    let cmd = headless::command(&session_for(job.plan, work, brief, settings));
    let done = session::run(&cmd, &job.work(), &job.plan.env, SESSION_TIMEOUT, log)?;
    out.cost += done.cost;
    job.log(&format!(
        "session: has_result={} error={} cost={:.3} answer={}",
        python_bool(done.has_result),
        python_bool(done.error),
        done.cost,
        answer_line(&done.answer)?
    ))?;
    if !done.has_result {
        out.failures.push(headless::NO_COST.to_owned());
        return Ok(false);
    }
    if done.error {
        out.failures.push("settling session failed".to_owned());
        return Ok(false);
    }
    Ok(true)
}

/// The Codex session of `_ask_model` (`codex_session`) and the checks after it; false when it gave no result or
/// spent more than the token cap.
fn codex_session(
    job: &Job,
    out: &mut Outcome,
    work: &Path,
    brief: &str,
    settings: &Path,
    log: &Path,
) -> Step<bool> {
    let prompt = format!("{brief}\n\n{ADDENDUM}");
    let spec = session_for(job.plan, work, &prompt, settings);
    let done = codex::ask(&job.plan.process, &spec, work, SESSION_TIMEOUT)?;
    codex::write_log(log, &done).map_err(os(log))?;
    out.tokens += done.tokens;
    job.log(&format!(
        "session: has_result={} error={} tokens={} answer=",
        python_bool(done.has_result),
        python_bool(!done.has_result),
        done.tokens,
    ))?;
    let cap = runner::token_cap(&job.plan.process);
    if i128::from(out.tokens) > cap {
        out.failures
            .push(format!("{} tokens exceeded the cap {cap}", out.tokens));
        return Ok(false);
    }
    if !done.has_result {
        out.failures
            .push(format!("the session ended without a result{}", done.reason));
        return Ok(false);
    }
    Ok(true)
}

/// `_ask_model`: the session; the verdicts file it wrote, or `None` with the failure recorded.
fn ask_model(job: &Job, out: &mut Outcome, pairs: &[PyValue]) -> Step<Option<PathBuf>> {
    let work = job.work();
    let (pairs_file, verdicts_file) = (work.join("pairs.json"), work.join("verdicts.json"));
    let dumped = dumps_with(
        &PyValue::List(pairs.to_vec()),
        Mode::Utf8,
        Layout::indented(1),
    );
    fs::write(&pairs_file, dumped.as_bytes()).map_err(os(&pairs_file))?;
    let settings = job.root.join("settings.json");
    kit::write_settings(&settings, Vec::new()).map_err(os(&settings))?;
    let brief = job
        .plan
        .brief
        .replace("{PAIRS_FILE}", &pairs_file.to_string_lossy())
        .replace("{VERDICTS_FILE}", &verdicts_file.to_string_lossy());
    let log = job.root.join("session.jsonl");
    if job.runner() == Runner::Codex {
        if !codex_session(job, out, &work, &brief, &settings, &log)? {
            return Ok(None);
        }
    } else if !claude_session(job, out, &work, &brief, &settings, &log)? {
        return Ok(None);
    }
    let why = verdicts::read(&verdicts_file).map_err(|()| {
        PyError::new(
            "RecursionError",
            "maximum recursion depth exceeded while decoding a JSON array from a unicode string",
        )
    })?;
    if let Some(why) = why {
        out.failures.push(why.to_owned());
        return Ok(None);
    }
    Ok(Some(verdicts_file))
}

/// `_summary`: `2 applied, 1 failed` for the result lines.
fn summary(lines: &[&str]) -> String {
    ["applied", "refused", "failed"]
        .into_iter()
        .filter_map(|word| {
            let count = lines
                .iter()
                .filter(|line| {
                    line.strip_prefix(word)
                        .is_some_and(|rest| rest.starts_with('\t'))
                })
                .count();
            (count > 0).then(|| format!("{count} {word}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `_apply`.
fn apply(job: &Job, out: &mut Outcome, verdicts_file: &Path) -> Step<()> {
    let applied = job.mem().call(&[
        "settle",
        "apply",
        "--verdicts",
        &verdicts_file.to_string_lossy(),
    ])?;
    job.log(&format!(
        "apply: exit {}\n{}\n{}",
        applied.code,
        py::strip(&applied.stdout),
        py::strip(&applied.stderr)
    ))?;
    if applied.code != 0 {
        out.failures.push(problem(&applied, "mem settle apply"));
        return Ok(());
    }
    let lines = py::splitlines(&applied.stdout);
    out.summary = summary(&lines);
    if lines.iter().any(|line| line.starts_with("failed\t")) {
        out.failures
            .push("a settling was only partly done: see the log".to_owned());
    }
    Ok(())
}

/// `work_steps`: pairs, the session, the apply.
fn work_steps(job: &Job, out: &mut Outcome) -> Step<()> {
    let work = job.work();
    make_private_dir(&work)?;
    let Some(pairs) = pending_pairs(job, out)? else {
        return Ok(());
    };
    job.log(&format!("pairs: {}", pairs.len()))?;
    out.pairs = pairs.len();
    if pairs.is_empty() {
        return Ok(()); // `pending` already judged the handles it looked at: nothing to ask a model
    }
    if job.runner() == Runner::Codex {
        if runner::find_codex(&job.plan.process).is_none() {
            out.failures.push(runner::NO_CODEX.to_owned());
            return Ok(());
        }
    } else if job.plan.claude.as_deref().is_none_or(str::is_empty) {
        out.failures.push(start::NO_CLAUDE.to_owned());
        return Ok(());
    }
    if let Some(verdicts_file) = ask_model(job, out, &pairs)? {
        apply(job, out, &verdicts_file)?;
    }
    Ok(())
}

/// `due_check`: (due, why not or the error).
pub(super) fn due_check(plan: &RunPlan) -> Step<(bool, String)> {
    let mem = Mem {
        exe: &plan.mem,
        store: &plan.store,
        env: &plan.child_env,
    };
    let minutes = py::repr_float(plan.minutes);
    let done = mem.call(&["settle", "due", "--minutes", &minutes])?;
    Ok(match done.code {
        0 => (true, py::strip(&done.stdout).to_owned()),
        1 => (
            false,
            "no new memories wait, or the last apply is recent".to_owned(),
        ),
        _ => (
            false,
            format!(
                "mem settle due failed: {}",
                truncate_failure(py::strip(if done.stderr.is_empty() {
                    &done.stdout
                } else {
                    &done.stderr
                }))
            ),
        ),
    })
}

/// `_finish`: the end status, written while the lock is still held.
fn finish(plan: &RunPlan, out: &Outcome) -> Step<()> {
    let finished = jobs::now();
    let reason = out.failures.join("; ");
    let Some(log_file) = &out.log_file else {
        if !out.failures.is_empty() {
            let failure = kit::failure_entry(PyValue::Float(finished), &reason, Some(text("")));
            kit::save_status(&plan.dir, vec![("failure", failure)], true)?;
        }
        return Ok(());
    };
    let failed = !out.failures.is_empty();
    let mut changes = vec![
        ("state", text(if failed { "failed" } else { "ok" })),
        ("finished", PyValue::Float(finished)),
        ("cost", PyValue::Float(out.cost)),
        ("tokens", PyValue::Int(i128::from(out.tokens))),
        ("runner", text(out.runner.clone())),
        ("reason", text(reason.clone())),
        (
            "pairs",
            PyValue::Int(i128::try_from(out.pairs).unwrap_or(i128::MAX)),
        ),
        ("summary", text(out.summary.clone())),
    ];
    if failed {
        changes.push((
            "failure",
            kit::failure_entry(
                PyValue::Float(finished),
                &reason,
                Some(text(log_file.to_string_lossy())),
            ),
        ));
    }
    kit::save_status(&plan.dir, changes, true).map(|_| ())
}

/// `_open_job`: the run folder and the `running` status.
fn open_job<'a>(
    plan: &'a RunPlan,
    out: &mut Outcome,
    previous: &[(String, PyValue)],
    now: f64,
) -> Step<Job<'a>> {
    let killed = kit::killed_run(previous, now);
    let root = kit::open_run_folder(&plan.dir, now)?;
    let log_file = root.join("log.txt");
    out.log_file = Some(log_file.clone());
    let mut changes = vec![
        ("state", text("running")),
        ("started", PyValue::Float(now)),
        ("finished", PyValue::Null),
        ("cost", PyValue::Float(0.0)),
        ("tokens", PyValue::Int(0)),
        ("runner", text(out.runner.clone())),
        ("reason", text("")),
        ("log", text(log_file.to_string_lossy())),
    ];
    if let Some(killed) = killed {
        changes.push(("failure", killed));
    }
    kit::save_status(&plan.dir, changes, true)?;
    Ok(Job { plan, root })
}

/// `_attempt`.
fn attempt(plan: &RunPlan, out: &mut Outcome) -> Step<()> {
    let now = jobs::now();
    let previous = kit::read_status(&plan.dir).map_err(PyError::value)?;
    let get = |key: &str| {
        previous
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, v)| v)
    };
    // a failed run is not retried at once: its pairs stay pending, and every write would start it again
    if get("state") == Some(&text("failed"))
        && now - jobs::number(get("finished").filter(|v| v.truthy())).unwrap_or(0.0)
            <= plan.minutes.max(FAILURE_WAIT) * 60.0
    {
        return Ok(());
    }
    plan.runner.clone()?.name().clone_into(&mut out.runner);
    let (due, why) = due_check(plan)?;
    if !due {
        if why.starts_with("mem settle due failed") {
            out.failures.push(why);
            finish(plan, out)?;
        }
        return Ok(());
    }
    let job = open_job(plan, out, &previous, now)?;
    job.log(&format!("start: budget {:.2}", plan.budget))?;
    work_steps(&job, out)?;
    if job.runner() == Runner::Codex && runner::over_cap(out.tokens, &plan.process) {
        out.failures.push(format!(
            "{} tokens reached the cap {}",
            out.tokens,
            runner::token_cap(&plan.process)
        ));
    }
    if out.cost > plan.budget + 1e-9 {
        out.failures.push(format!(
            "cost {:.2} USD is over the budget {:.2}",
            out.cost, plan.budget
        ));
    }
    finish(plan, out)
}

/// `cmd_run`: the exit code (always 0, as Python's), or 128 plus the signal of an interrupt. An interrupt is not a
/// failure of the run: as with Python's `KeyboardInterrupt`, which `except Exception` does not catch, the `running`
/// status stays as it is, the lock is released, and nothing after the interrupted step starts. The entry installs the handlers, not this function.
pub(super) fn start(plan: &RunPlan) -> i32 {
    let lock = match jobs::take_lock(&plan.dir) {
        Ok(Some(lock)) => lock,
        Ok(None) => return 0,
        Err(error) => {
            text_mode::write_stderr(&format!("mem-settle: {}\n", error.text()));
            return 1;
        }
    };
    let mut out = Outcome::default();
    let attempted = attempt(plan, &mut out);
    let interrupted = interrupt::requested();
    if let (Err(error), None) = (attempted, interrupted) {
        out.failures.push(truncate_failure(&format!(
            "{}: {}",
            error.error().name,
            error.error().message
        )));
        // a status that cannot be written leaves stderr as the only place for the reason
        if let Err(unsaved) = finish(plan, &out) {
            text_mode::write_stderr(&format!("mem-settle: {}\n", unsaved.error().message));
        }
    }
    drop(lock);
    interrupted.map_or(0, |signal| {
        text_mode::write_stderr(&format!(
            "mem-settle: interrupted by {}\n",
            interrupt::name(signal)
        ));
        interrupt::exit_code(signal)
    })
}

#[cfg(test)]
mod tests {
    use super::{RunPlan, session_for};
    use mem_core::headless::permission_path;
    use mem_core::runner::Runner;
    use std::collections::HashMap;

    #[test]
    fn a_session_may_touch_its_work_folder_and_run_no_shell() {
        let tmp = std::env::temp_dir();
        let plan = RunPlan {
            runner: Ok(Runner::Claude),
            process: HashMap::new(),
            store: tmp.clone(),
            dir: tmp.clone(),
            claude: Some("claude".to_owned()),
            budget: 0.5,
            minutes: 0.0,
            env: HashMap::new(),
            child_env: HashMap::new(),
            mem: tmp.join("mem"),
            brief: String::new(),
        };
        let work = tmp.join("w");
        let spec = session_for(&plan, &work, "brief", &tmp.join("s.json"));
        assert!(spec.disallowed.iter().any(|tool| tool == "Bash"));
        let inside = format!("{}/**)", permission_path(&work));
        assert_eq!(spec.allowed.len(), 3);
        assert!(
            spec.allowed
                .iter()
                .all(|rule| !rule.starts_with("Bash") && rule.ends_with(&inside))
        );
    }
}
