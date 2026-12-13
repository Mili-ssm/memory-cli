//! `mem-settle run` (`cmd_run` and what it calls): the run lock, the gates, the run folder, the pairs, one Haiku
//! session, the apply, the end status. Every write follows Python's order. Anything after the lock that fails is
//! recorded as a `failed` status with Python's `Class: message` text, as `cmd_run` does.

use super::child::{Done, Mem};
use super::codex;
use super::plan::RunPlan;
use super::verdicts;
use crate::driver::jobs::{self, json::Json, json::parse};
use mem_core::config::local_time;
use mem_core::files::io_error;
use mem_core::headless::{self, Errors, ParseError, Parsed, RunError, Session};
use mem_core::platform::file_journal::take_run_lock;
use mem_core::platform::text_mode;
use mem_core::platform::{files, locks};
use mem_core::py::{self, PyError};
use mem_core::runner::{self, Runner};
use serde_json::Value;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FAILURE_WAIT: f64 = 30.0;
const KEEP_SECONDS: f64 = 30.0 * 86400.0;
const SESSION_TIMEOUT: Duration = Duration::from_secs(600);
const FAILURE_CAP: usize = 150;
#[cfg(unix)]
const PRIVATE_MODE: u32 = 0o700;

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

type Step<T> = Result<T, PyError>;

/// `time.strftime(format)`: the local time now.
fn clock(format: &str) -> Step<String> {
    local_time(jobs::now(), format).ok_or_else(|| {
        PyError::new(
            "OverflowError",
            "timestamp out of range for platform time_t",
        )
    })
}

/// `f"{type}: {exc}"[:150]`.
fn cut(text: &str) -> String {
    text.chars().take(FAILURE_CAP).collect()
}

fn os(path: &Path) -> impl Fn(std::io::Error) -> PyError + '_ {
    move |error| io_error(path, &error)
}

fn text(value: impl Into<String>) -> Json {
    Json::Str(value.into())
}

impl Job<'_> {
    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn runner(&self) -> Runner {
        self.plan.runner.clone().unwrap_or(Runner::Claude)
    }

    fn mem(&self) -> Mem<'_> {
        Mem {
            exe: &self.plan.mem,
            store: &self.plan.store,
            env: &self.plan.child_env,
        }
    }

    /// `Job.log`.
    fn log(&self, line: &str) -> Step<()> {
        let path = self.root.join("log.txt");
        let mut options = fs::OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path).map_err(os(&path))?;
        file.write_all(format!("{} {line}\n", clock("%H:%M:%S")?).as_bytes())
            .map_err(os(&path))
    }
}

/// `_problem`: `{what} failed: {(stderr or stdout).strip()[:150]}`.
fn problem(done: &Done, what: &str) -> String {
    let said = if done.stderr.is_empty() {
        &done.stdout
    } else {
        &done.stderr
    };
    format!("{what} failed: {}", cut(py::strip(said)))
}

/// `_pending_pairs`: the look-alike pairs, or `None` with the failure recorded.
fn pending_pairs(job: &Job, out: &mut Outcome) -> Step<Option<Vec<Json>>> {
    let found = job.mem().call(&["settle", "pending", "--json"])?;
    if found.code != 0 {
        out.failures.push(problem(&found, "mem settle pending"));
        return Ok(None);
    }
    if let Ok(Some(Json::List(pairs))) = parse(&found.stdout) {
        return Ok(Some(pairs));
    }
    out.failures
        .push("mem settle pending gave no JSON list".to_owned());
    Ok(None)
}

/// `' '.join(answer.split())[:200]`, or Python's `AttributeError` for an answer that is no text.
fn answer_line(answer: &Value) -> Step<String> {
    let kind = match answer {
        Value::String(text) => return Ok(py::squash(text).chars().take(200).collect()),
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
        Value::Null => "NoneType",
    };
    Err(PyError::new(
        "AttributeError",
        format!("'{kind}' object has no attribute 'split'"),
    ))
}

pub(super) fn session_for(plan: &RunPlan, work: &Path, brief: &str, settings: &Path) -> Session {
    let rule = |tool: &str| format!("{tool}({}/**)", headless::permission_path(work));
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

/// `session`: the raw stream goes to `log` once the session ended, then it is read.
fn session(job: &Job, cmd: &[String], log: &Path) -> Step<Parsed> {
    let raw = headless::run_raw(
        cmd,
        &job.work(),
        &job.plan.env,
        SESSION_TIMEOUT,
        Errors::Strict,
        &Instant::now,
    )
    .map_err(|error| match error {
        RunError::Io(error) => io_error(Path::new(cmd.first().map_or("", String::as_str)), &error),
        RunError::Decode(error) => PyError::new("UnicodeDecodeError", error.to_string()),
    })?;
    fs::write(log, raw.stdout.as_bytes()).map_err(os(log))?;
    headless::parse(&raw.stdout).map_err(|error| match error {
        ParseError::Raises(raised) => PyError::new(raised.class, raised.message),
        // Python reads what this port cannot (`NaN`, a lone surrogate, nesting past 128): see the report
        ParseError::OnlyPython => PyError::new(
            "ValueError",
            "the session output holds JSON this build does not read",
        ),
    })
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
    let done = session(job, &cmd, log)?;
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
    let prompt = format!("{brief}\n\n{}", codex::ADDENDUM);
    let spec = session_for(job.plan, work, &prompt, settings);
    let done = codex::ask(job.plan, &spec, work, SESSION_TIMEOUT)?;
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
fn ask_model(job: &Job, out: &mut Outcome, pairs: &[Json]) -> Step<Option<PathBuf>> {
    let work = job.work();
    let (pairs_file, verdicts_file) = (work.join("pairs.json"), work.join("verdicts.json"));
    let dumped = Json::List(pairs.to_vec()).dumps_indented();
    fs::write(&pairs_file, dumped.as_bytes()).map_err(os(&pairs_file))?;
    let settings = job.root.join("settings.json");
    fs::write(
        &settings,
        Json::Obj(vec![("disableAllHooks".to_owned(), Json::Bool(true))])
            .dumps()
            .as_bytes(),
    )
    .map_err(os(&settings))?;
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

fn python_bool(flag: bool) -> &'static str {
    if flag { "True" } else { "False" }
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
    #[cfg_attr(
        not(unix),
        allow(unused_mut, reason = "only the Unix body sets the mode")
    )]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, PRIVATE_MODE);
    builder.create(&work).map_err(os(&work))?;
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
        out.failures
            .push("no claude binary (--claude, CLAUDE_CODE_EXECPATH or PATH)".to_owned());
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
                cut(py::strip(if done.stderr.is_empty() {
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
            let failure = Json::Obj(vec![
                ("at".into(), Json::Float(finished)),
                ("reason".into(), text(reason)),
                ("log".into(), text("")),
            ]);
            jobs::save_status(&plan.dir, vec![("failure", failure)])?;
        }
        return Ok(());
    };
    let failed = !out.failures.is_empty();
    let mut changes = vec![
        ("state", text(if failed { "failed" } else { "ok" })),
        ("finished", Json::Float(finished)),
        ("cost", Json::Float(out.cost)),
        ("tokens", Json::Int(out.tokens)),
        ("runner", text(out.runner.clone())),
        ("reason", text(reason.clone())),
        (
            "pairs",
            Json::Int(i64::try_from(out.pairs).unwrap_or(i64::MAX)),
        ),
        ("summary", text(out.summary.clone())),
    ];
    if failed {
        changes.push((
            "failure",
            Json::Obj(vec![
                ("at".into(), Json::Float(finished)),
                ("reason".into(), text(reason)),
                ("log".into(), text(log_file.to_string_lossy())),
            ]),
        ));
    }
    jobs::save_status(&plan.dir, changes).map(|_| ())
}

/// `_open_job`: the run folder and the `running` status.
fn open_job<'a>(
    plan: &'a RunPlan,
    out: &mut Outcome,
    previous: &[(String, Json)],
    now: f64,
) -> Step<Job<'a>> {
    let field = |key: &str| {
        previous
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, v)| v.clone())
    };
    let probe: Vec<(String, Json)> = ["state", "started", "log"]
        .into_iter()
        .map(|key| (key.to_owned(), field(key).unwrap_or(Json::Null)))
        .collect();
    let stale = jobs::failure(&probe, now);
    let root = plan.dir.join("runs").join(format!(
        "{}-{}",
        clock("%Y%m%d-%H%M%S")?,
        std::process::id()
    ));
    files::private_dir(&root).map_err(os(&root))?;
    jobs::prune_runs_older(&plan.dir.join("runs"), now, KEEP_SECONDS);
    let log_file = root.join("log.txt");
    out.log_file = Some(log_file.clone());
    let mut changes = vec![
        ("state", text("running")),
        ("started", Json::Float(now)),
        ("finished", Json::Null),
        ("cost", Json::Float(0.0)),
        ("tokens", Json::Int(0)),
        ("runner", text(out.runner.clone())),
        ("reason", text("")),
        ("log", text(log_file.to_string_lossy())),
    ];
    if let Some(stale) = stale
        && !field("failure").is_some_and(|value| value.truthy())
    {
        changes.push(("failure", stale));
    }
    jobs::save_status(&plan.dir, changes)?;
    Ok(Job { plan, root })
}

/// `_attempt`.
fn attempt(plan: &RunPlan, out: &mut Outcome) -> Step<()> {
    let now = jobs::now();
    let previous = jobs::read_status(&plan.dir).unwrap_or_default();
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

/// `cmd_run`: the exit code (always 0, as Python's).
pub(super) fn start(plan: &RunPlan) -> i32 {
    let lock = match take_run_lock(&plan.dir) {
        Ok(Some(lock)) => lock,
        Ok(None) => return 0,
        Err(error) => {
            text_mode::write_stderr(&format!("mem-settle: {}\n", error.text()));
            return 1;
        }
    };
    let mut out = Outcome::default();
    if let Err(error) = attempt(plan, &mut out) {
        out.failures
            .push(cut(&format!("{}: {}", error.name, error.message)));
        let _ = finish(plan, &out);
    }
    locks::release(lock);
    0
}
