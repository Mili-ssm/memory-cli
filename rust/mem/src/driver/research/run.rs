//! One run (`Run`, `research`, `_run_guarded`): the run folder with its status and log, the spend and the clock, the
//! sessions, and the steps one after the other down to the report.

use super::contrast::{self, Web};
use super::memory;
use super::report::{self, State};
use super::text::{head, shown};
use crate::driver::mem_child::Mem;
use crate::driver::session::{answer_text, python_bool, run_until};
use crate::driver::{Step, jobs, os};
use mem_core::config::{self, Env};
use mem_core::files::{resolve, store_hash};
use mem_core::headless::NO_COST;
use mem_core::platform::{files, interrupt, text_mode};
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// `EPSILON`: a budget below this counts as spent.
const EPSILON: f64 = 1e-9;
/// `KEEP_SECONDS`.
const KEEP_SECONDS: f64 = 30.0 * 86400.0;
/// What the sessions of the memory step may spend of the budget, at most each.
pub(super) const MEMORY_SHARE: f64 = 0.15;

/// Why a step does not go on.
pub(super) enum Halt {
    /// `StopError`: the run ends here and reports what it has.
    Stop(String),
    /// Any other exception: the run is `failed`, exit 1.
    Crash(PyError),
    /// `KeyboardInterrupt`: no report and no end status, as Python leaves it.
    Interrupted,
}

impl From<PyError> for Halt {
    fn from(error: PyError) -> Self {
        if error.name == "KeyboardInterrupt" {
            Self::Interrupted
        } else {
            Self::Crash(error)
        }
    }
}

pub(super) type Flow<T> = Result<T, Halt>;

/// What every step of a run needs besides the folder.
pub(super) struct Context {
    pub claude: String,
    pub store: PathBuf,
    /// `headless.session_env()`: no `MEM_*`, no plugin variable, no `mem` on `PATH`.
    pub session_env: HashMap<String, String>,
    /// `resources.child_env(mem_env(store))`: the environment of the `mem` calls.
    pub child_env: HashMap<String, String>,
    pub mem: PathBuf,
    pub settings: PathBuf,
}

impl Context {
    pub(super) fn mem(&self) -> Mem<'_> {
        Mem {
            exe: &self.mem,
            store: &self.store,
            env: &self.child_env,
        }
    }
}

/// One run's folder, spend and clock.
pub(super) struct Run {
    pub folder: PathBuf,
    pub budget: f64,
    deadline: Instant,
    pub cost: f64,
    sessions: Vec<PyValue>,
}

impl Run {
    fn new(folder: PathBuf, budget: f64, seconds: f64) -> Self {
        Self {
            folder,
            budget,
            deadline: Instant::now() + Duration::from_secs_f64(seconds),
            cost: 0.0,
            sessions: Vec::new(),
        }
    }

    /// The moment the run's time is over: nothing runs past it.
    pub(super) fn until(&self) -> Instant {
        self.deadline
    }

    pub(super) fn sessions(&self) -> usize {
        self.sessions.len()
    }

    fn left(&self) -> f64 {
        self.budget - self.cost
    }

    fn seconds_left(&self) -> f64 {
        let now = Instant::now();
        if now <= self.deadline {
            (self.deadline - now).as_secs_f64()
        } else {
            -(now - self.deadline).as_secs_f64()
        }
    }

    pub(super) fn log(&self, text: &str) -> Step<()> {
        jobs::append_log(&self.folder, &shown(text))
    }

    pub(super) fn save(&self, changes: Vec<(&str, PyValue)>) -> Step<()> {
        jobs::save_status(&self.folder, changes, true).map(|_| ())
    }

    /// `step_dir`: `<folder>/<name>`, with its private `work` folder.
    pub(super) fn step_dir(&self, name: &str) -> Step<PathBuf> {
        let folder = self.folder.join(name);
        let work = folder.join("work");
        files::private_dir(&work).map_err(os(&work))?;
        Ok(folder)
    }

    /// `gate`: the `--max-budget-usd` of the next session.
    pub(super) fn gate(&self, share: Option<f64>) -> Flow<f64> {
        if self.left() <= EPSILON {
            return Err(Halt::Stop(format!(
                "budget spent ({:.2} of {:.2} USD)",
                self.cost, self.budget
            )));
        }
        if self.seconds_left() <= 0.0 {
            return Err(Halt::Stop("time limit reached".to_owned()));
        }
        Ok(share.map_or_else(|| self.left(), |share| self.left().min(share * self.budget)))
    }

    /// `session`: runs one session in `cwd`, keeps its prompt and stream in the step's `folder`, counts its spend.
    pub(super) fn session(
        &mut self,
        name: &str,
        cmd: &[String],
        (folder, cwd): (&Path, &Path),
        env: &HashMap<String, String>,
        prompt: &str,
    ) -> Flow<Finished> {
        let brief = folder.join("brief.txt");
        fs::write(&brief, prompt).map_err(os(&brief))?;
        let started = Instant::now();
        let timeout = Duration::from_secs_f64(self.seconds_left().max(1.0));
        let ended = run_until(cmd, cwd, env, timeout, &folder.join("session.jsonl"))?;
        let (done, raw) = (ended.parsed, ended.raw);
        self.cost += done.cost;
        let wall = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
        self.sessions.push(PyValue::Dict(vec![
            ("step".to_owned(), PyValue::Str(name.to_owned())),
            ("cost".to_owned(), PyValue::Float(done.cost)),
            ("wall".to_owned(), PyValue::Float(wall)),
        ]));
        self.save(vec![
            ("cost", PyValue::Float(self.cost)),
            ("sessions", PyValue::List(self.sessions.clone())),
        ])?;
        self.log(&format!(
            "{name}: has_result={} error={} cost={:.3} {}",
            python_bool(done.has_result),
            python_bool(done.error),
            done.cost,
            ended.failed.as_deref().unwrap_or("")
        ))?;
        if let Some(failed) = ended.failed {
            return Err(Halt::Stop(failed));
        }
        if !done.has_result {
            return Err(Halt::Stop(NO_COST.to_owned()));
        }
        if done.error {
            let said = py::squash(answer_text(&done.answer, "split")?);
            return Err(Halt::Stop(format!(
                "the {name} session failed: {}",
                head(&said, 150)
            )));
        }
        Ok(Finished { parsed: done, raw })
    }
}

/// A session that ran to a good result: what it answered, and its stream (`session`'s dict with its `raw`).
pub(super) struct Finished {
    pub parsed: mem_core::headless::Parsed,
    pub raw: String,
}

/// `runs_dir`: `<state>/research/<12 hex of the SHA-1 of the store path>/runs`.
fn runs_dir(store: &Path, env: &Env) -> Step<PathBuf> {
    let state =
        config::state_dir(env).ok_or_else(|| PyError::new("RuntimeError", "no state folder"))?;
    let hash = store_hash(&resolve(store).to_string_lossy());
    Ok(state.join("research").join(hash).join("runs"))
}

/// What a run needs to say on the way: the question, the depth and the limits.
pub(super) struct Plan<'a> {
    pub question: &'a str,
    pub depth: &'a str,
    pub budget: f64,
    pub seconds: f64,
    /// What the depths with a web step need; `None` for `memory`.
    pub web: Option<Web<'a>>,
}

/// The steps by depth; a `StopError` ends the run and is reported.
fn steps(run: &mut Run, ctx: &Context, plan: &Plan, state: &mut State) -> Flow<()> {
    state.need = Some(memory::step(run, ctx, plan.question)?);
    if let Some(web) = &plan.web {
        contrast::step(run, ctx, plan.question, web, state)?;
    }
    Ok(())
}

/// `_run_steps` and `_run_guarded`: the exit code, or `Err` with the signal of an interrupt.
fn guarded(run: &mut Run, ctx: &Context, plan: &Plan, state: &mut State) -> Result<i32, i32> {
    let outcome = match steps(run, ctx, plan, state) {
        Err(Halt::Stop(why)) => {
            state.stopped = Some(why.clone());
            run.log(&format!("stopped: {why}")).map_err(Halt::from)
        }
        other => other,
    };
    let outcome = outcome.and_then(|()| {
        let label = if state.stopped.is_some() {
            "stopped"
        } else {
            "ok"
        };
        end_status(run, label, state.stopped.as_deref().unwrap_or("")).map_err(Halt::from)
    });
    match outcome {
        Ok(()) | Err(Halt::Stop(_)) => Ok(0),
        Err(Halt::Crash(error)) => {
            let why = head(&format!("{}: {}", error.name, error.message), 200);
            state.stopped = Some(why.clone());
            let _ = end_status(run, "failed", &why);
            Ok(1)
        }
        Err(Halt::Interrupted) => Err(interrupt::requested().unwrap_or(2)),
    }
}

/// The last `run.save` of a run.
fn end_status(run: &Run, label: &str, reason: &str) -> Step<()> {
    run.save(vec![
        ("state", PyValue::Str(label.to_owned())),
        ("finished", PyValue::Float(jobs::now())),
        ("reason", PyValue::Str(reason.to_owned())),
    ])
}

/// The folder of a run: new, and private. One that exists already (a run of the same second and process id, or a
/// folder someone left there) is an error: a run never writes into another's files.
fn new_folder(base: &Path, name: &str) -> Step<PathBuf> {
    let folder = base.join(name);
    files::mkdir_private_new(&folder).map_err(os(&folder))?;
    Ok(folder)
}

/// The folders of a run, its status and its settings: `research` up to the first step.
fn open(
    ctx_of: impl FnOnce(&Path) -> Context,
    plan: &Plan,
    store: &Path,
    env: &Env,
) -> Step<(Run, Context)> {
    let base = runs_dir(store, env)?;
    files::private_dir(&base).map_err(os(&base))?;
    jobs::prune_runs_older(&base, jobs::now(), KEEP_SECONDS);
    let name = format!("{}-{}", jobs::clock("%Y%m%d-%H%M%S")?, std::process::id());
    let folder = new_folder(&base, &name)?;
    let run = Run::new(folder.clone(), plan.budget, plan.seconds);
    run.save(vec![
        ("state", PyValue::Str("running".to_owned())),
        ("started", PyValue::Float(jobs::now())),
        ("depth", PyValue::Str(plan.depth.to_owned())),
        ("question", PyValue::Str(plan.question.to_owned())),
        ("budget", PyValue::Float(plan.budget)),
        ("cost", PyValue::Float(0.0)),
    ])?;
    let ctx = ctx_of(&folder);
    fs::write(&ctx.settings, "{\"disableAllHooks\": true}").map_err(os(&ctx.settings))?;
    Ok((run, ctx))
}

/// `research` from the folder on: the exit code (128 plus the signal after an interrupt).
pub(super) fn start(
    ctx_of: impl FnOnce(&Path) -> Context,
    plan: &Plan,
    store: &Path,
    env: &Env,
) -> i32 {
    let (mut run, ctx) = match open(ctx_of, plan, store, env) {
        Ok(opened) => opened,
        Err(error) => return crashed(&error),
    };
    let mut state = State::new(plan.web.is_some());
    let code = match guarded(&mut run, &ctx, plan, &mut state) {
        Ok(code) => code,
        Err(signal) => {
            text_mode::write_stderr(&format!(
                "mem-research: interrupted by {}\n",
                interrupt::name(signal)
            ));
            return interrupt::exit_code(signal);
        }
    };
    let text = report::text(plan.question, &run, &state);
    for (name, content) in [
        ("answers.txt", report::answers(&state)),
        ("report.txt", text.clone()),
    ] {
        let path = run.folder.join(name);
        if let Err(error) = fs::write(&path, content) {
            return crashed(&mem_core::files::io_error(&path, &error));
        }
    }
    text_mode::write_stdout(&format!("{text}\n"));
    code
}

/// An error Python lets out of the run: its traceback ends the process with 1.
pub(super) fn crashed(error: &PyError) -> i32 {
    text_mode::write_stderr(&format!("mem-research: {}\n", error.text()));
    1
}

#[cfg(test)]
mod tests {
    use super::new_folder;

    #[test]
    fn a_run_folder_that_exists_is_an_error_and_is_left_as_it_was() {
        let base = tempfile::tempdir().unwrap();
        let made = new_folder(base.path(), "20261218-101010-7").unwrap();
        std::fs::write(made.join("status.json"), "mine").unwrap();
        assert!(new_folder(base.path(), "20261218-101010-7").is_err());
        assert_eq!(
            std::fs::read_to_string(made.join("status.json")).unwrap(),
            "mine"
        );
    }
}
