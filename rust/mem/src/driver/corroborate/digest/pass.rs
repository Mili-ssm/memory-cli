//! One run of the step: what it reads, what it asks, what it writes.

use super::super::ask::{CHECK_MODEL, PROPOSE_MODEL};
use super::super::ask_file::{AskJob, ask};
use super::super::briefs::{DIGEST_BRIEF, DIGEST_CHECK_BRIEF};
use super::super::journal::write_private;
use super::super::shared::claude_of;
use super::sheet;
use crate::driver::{Step, env::global_memories, env::process_vars, jobs, os};
use mem_core::config::{self, Env};
use mem_core::corroborate::{FILL_FAILURES, SessionLimits, Spend};
use mem_core::memories::rules::{
    Counts, Digest, DigestState, Proposals, Ruled, Topics, Unhashable, Verdicts, Work, asked_print,
    blocks, decide, pair_text, pairs, pruned, read_digest, topics_of, validate, verdicts_of, work,
    write_digest,
};
use mem_core::memories::{Memory, Scope, load_memories};
use mem_core::platform::state_file::{self, StateFile};
use mem_core::platform::{interrupt, safe_io};
use mem_core::py::PyError;
use mem_core::py::json::value::{PyValue, parse_value_wide};
use mem_core::py::json::{self, Mode};
use mem_core::runner::{self, Runner};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const STATE_NAME: &str = "digest-attempts.json";
const WRITER_OUT: &str = "digest-write.json";
const CHECK_OUT: &str = "digest-check.json";
const PRIVATE_FILE_MODE: u32 = 0o600;
const UNWRITTEN: &str = "the digest or its state could not be written";
const DIGEST_NAME: &str = "rules-digest.json";

/// What the caller decides. `runner` is the `--runner` flag.
#[derive(Debug, Clone)]
pub(in crate::driver::corroborate) struct Params {
    pub claude: Option<String>,
    pub runner: Option<String>,
    pub budget: f64,
    pub apply: bool,
    pub sheet: Option<PathBuf>,
}

/// `digest_auto`'s result.
#[derive(Debug, Clone, Default, PartialEq)]
pub(in crate::driver::corroborate) struct Outcome {
    pub topics: usize,
    pub counts: Counts,
    pub cost: f64,
    pub stopped: Option<String>,
}

impl Outcome {
    /// The value Python prints, keys in its order, the cost rounded to 6 places.
    pub(in crate::driver::corroborate) fn value(&self) -> PyValue {
        let int = |n: usize| PyValue::Int(n as i128);
        let c = self.counts;
        let cost = format!("{:.6}", self.cost).parse().unwrap_or(self.cost);
        let stopped = self.stopped.clone().map_or(PyValue::Null, PyValue::Str);
        let fields = [
            ("topics", int(self.topics)),
            ("headings_written", int(c.headings_written)),
            ("lines_written", int(c.lines_written)),
            ("refused_code", int(c.refused_code)),
            ("refused_check", int(c.refused_check)),
            ("missing", int(c.missing)),
            ("unjudged", int(c.unjudged)),
            ("cost", PyValue::Float(cost)),
            ("stopped", stopped),
        ];
        PyValue::Dict(fields.map(|(k, v)| (k.to_owned(), v)).into())
    }

    pub(in crate::driver::corroborate) fn to_json(&self) -> String {
        self.value().dumps(Mode::AsciiSurrogateEscape)
    }

    fn stop(mut self, why: impl Into<String>) -> Self {
        self.stopped = Some(why.into());
        self
    }
}

/// What the two sessions gave.
struct Answers {
    proposed: Proposals,
    verdicts: Verdicts,
}

/// Why the sessions gave nothing to rule on.
enum NoAnswer {
    /// A failed session, counted against the texts, with the reason.
    Session(String),
    /// An interrupt or an error of this process.
    Error(PyError),
}

impl From<PyError> for NoAnswer {
    fn from(error: PyError) -> Self {
        Self::Error(error)
    }
}

fn unhashable(_: Unhashable) -> PyError {
    PyError::new("UnicodeEncodeError", "a lesson that cannot be encoded")
}

/// `digest_auto`: a failure is a result with `stopped` set.
///
/// # Errors
/// `KeyboardInterrupt`.
pub(in crate::driver::corroborate) fn digest_auto(
    params: &Params,
    folder: &Path,
    env: &Env,
) -> Step<Outcome> {
    let mut result = Outcome::default();
    match guarded(params, folder, env, &mut result) {
        Ok(()) => Ok(result),
        Err(error) if error.name == "KeyboardInterrupt" || interrupt::requested().is_some() => {
            Err(error)
        }
        Err(error) => Ok(result.stop(format!("the step failed: {}", error.text()))),
    }
}

fn guarded(params: &Params, folder: &Path, env: &Env, result: &mut Outcome) -> Step<()> {
    let Some(lock) = jobs::take_lock(folder)? else {
        result.stopped = Some("a run is going".to_owned());
        return Ok(());
    };
    // no paid run while the folder's status file cannot be used
    let done = match jobs::read_status(folder) {
        Ok(_) => locked(params, folder, env, result),
        Err(why) => {
            result.stopped = Some(why);
            Ok(())
        }
    };
    drop(lock);
    done
}

/// The state file's value, or why the pass may not run on it: it is there and cannot be used, so nothing may replace
/// it.
fn read_state(path: &Path) -> Result<DigestState, String> {
    match state_file::read(path, parse_value_wide) {
        StateFile::Missing => Ok(DigestState::from_value(&PyValue::Null)),
        StateFile::Value(value) => Ok(DigestState::from_value(&value)),
        StateFile::Unusable(why) => Err(state_file::refusal(path.display(), &why)),
    }
}

/// The digest the pass writes over, or why it may not: `read_digest` takes a file it cannot read, or one that is
/// not strict JSON, for an empty digest, and the pass would pay a session and write over it.
fn stored_digest(data: &Path) -> Result<Digest, String> {
    let path = data.join(DIGEST_NAME);
    if let StateFile::Unusable(why) = state_file::read(&path, parse_value_wide) {
        return Err(state_file::refusal(path.display(), &why));
    }
    if json::read_text(&path).is_some_and(|text| !matches!(json::parse(&text), Ok(Some(_)))) {
        return Err(format!(
            "{} holds JSON this build cannot read: remove it",
            path.display()
        ));
    }
    Ok(read_digest(Some(data)))
}

fn write_state(folder: &Path, state: &DigestState) -> Step<()> {
    let path = folder.join(STATE_NAME);
    let text = state.to_value().dumps(Mode::AsciiSurrogateEscape);
    safe_io::replace_file(&path, text.as_bytes(), Some(PRIVATE_FILE_MODE)).map_err(os(&path))
}

/// The ready global lessons.
fn lessons(env: &Env) -> Vec<Memory> {
    let mut found = global_memories(env)
        .map(|folder| load_memories(&folder, Scope::Global))
        .unwrap_or_default();
    found.retain(|m| m.error.is_none());
    found
}

fn locked(params: &Params, folder: &Path, env: &Env, result: &mut Outcome) -> Step<()> {
    let lessons = lessons(env);
    let Some(data) = config::state_dir(env) else {
        result.stopped = Some("no state folder".to_owned());
        return Ok(());
    };
    let stored = match stored_digest(&data) {
        Ok(stored) => stored,
        Err(why) => {
            result.stopped = Some(why);
            return Ok(());
        }
    };
    let state = match read_state(&folder.join(STATE_NAME)) {
        Ok(state) => state,
        Err(why) => {
            result.stopped = Some(why);
            return Ok(());
        }
    };
    let topics = topics_of(&lessons, &config::today(env));
    let works = work(&topics, &stored, &state).map_err(unhashable)?;
    result.topics = works.len();
    let mut process = process_vars()
        .ok_or_else(|| PyError::new("UnicodeDecodeError", "the environment is not UTF-8"))?;
    if let Some(flag) = &params.runner {
        process.insert("MEM_RUNNER".to_owned(), flag.clone());
    }
    let pass = Pass {
        params,
        folder,
        data: &data,
        stored: &stored,
        topics: &topics,
        works: &works,
        spend: Spend::new(runner_of(&process, env)?),
        process,
    };
    pass.run(state, env, result)
}

/// `resolve_runner(None)` with the flag pinned as `MEM_RUNNER`.
fn runner_of(process: &HashMap<String, String>, env: &Env) -> Step<Runner> {
    let line = config::config_line(env, "runner");
    let var = |name: &str| process.get(name).map_or("", String::as_str);
    runner::resolve(&[
        ("MEM_RUNNER", var("MEM_RUNNER")),
        (
            "the runner config file",
            line.as_deref().unwrap_or_default(),
        ),
        ("MEM_RUNNER_OPTION", var("MEM_RUNNER_OPTION")),
    ])
}

/// One run of the step past the lock.
struct Pass<'a> {
    params: &'a Params,
    folder: &'a Path,
    data: &'a Path,
    stored: &'a Digest,
    topics: &'a Topics<'a>,
    works: &'a [Work<'a>],
    spend: Spend,
    process: HashMap<String, String>,
}

impl Pass<'_> {
    fn run(mut self, mut state: DigestState, env: &Env, result: &mut Outcome) -> Step<()> {
        if self.works.is_empty() {
            return self.idle(&state);
        }
        let fingerprint = asked_print(self.works).map_err(unhashable)?;
        if state.failures_of(&fingerprint) >= FILL_FAILURES {
            result.topics = 0;
            result.stopped = Some("waiting for the lessons to change".to_owned());
            return Ok(());
        }
        let Some(claude) = claude_of(self.params.claude.as_deref(), env) else {
            result.stopped = Some("no claude binary".to_owned());
            return Ok(());
        };
        let why = match self.sessions(&claude, &mut result.cost) {
            Ok(answers) => match self.apply(&state, &answers)? {
                Some(ruled) => {
                    self.report(&ruled, &answers, result);
                    return Ok(());
                }
                None => UNWRITTEN.to_owned(),
            },
            Err(NoAnswer::Session(why)) => why,
            Err(NoAnswer::Error(error)) => return Err(error),
        };
        state.count_failure(&fingerprint);
        // the state file may be what cannot be written: the result still says why the step stopped
        if self.params.apply {
            let _ = write_state(self.folder, &state);
        }
        result.stopped = Some(why);
        Ok(())
    }

    /// Nothing to ask, but what no longer applies still goes.
    fn idle(&self, state: &DigestState) -> Step<()> {
        if !self.params.apply {
            return Ok(());
        }
        let (digest, pruned_state) = pruned(self.stored, state, self.topics).map_err(unhashable)?;
        if digest != *self.stored {
            write_digest(self.data, &digest).map_err(os(self.data))?;
        }
        if pruned_state != *state {
            write_state(self.folder, &pruned_state)?;
        }
        Ok(())
    }

    /// The writer's answer, then the checker's on the lines the code checks let through.
    fn sessions(&mut self, claude: &str, cost: &mut f64) -> Result<Answers, NoAnswer> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("mem-corroborate-digest-").rand_bytes(8);
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let scratch = builder
            .tempdir()
            .map_err(os(Path::new("a scratch folder")))?;
        let settings = scratch.path().join("settings.json");
        write_private(&settings, br#"{"disableAllHooks": true}"#).map_err(os(&settings))?;
        let text = blocks(self.works);
        let job = AskJob {
            template: DIGEST_BRIEF,
            text: &text,
            text_key: "topics",
            out_name: WRITER_OUT,
        };
        let limits = SessionLimits {
            model: PROPOSE_MODEL,
            max_budget: self.params.budget,
        };
        let asked = ask(
            claude,
            scratch.path(),
            "write",
            limits,
            job,
            &mut self.spend,
            &self.process,
        )?;
        *cost += asked.cost;
        let proposed = asked
            .payload
            .and_then(|payload| validate(&payload, self.works).ok())
            .ok_or_else(|| {
                NoAnswer::Session(format!(
                    "the writer session gave no usable answer{}",
                    asked.why
                ))
            })?;
        let judged = pairs(self.works, &proposed);
        if judged.is_empty() {
            return Ok(Answers {
                proposed,
                verdicts: Verdicts::new(),
            });
        }
        let text = pair_text(&judged);
        let job = AskJob {
            template: DIGEST_CHECK_BRIEF,
            text: &text,
            text_key: "pairs",
            out_name: CHECK_OUT,
        };
        let limits = SessionLimits {
            model: CHECK_MODEL,
            max_budget: self.params.budget,
        };
        let asked = ask(
            claude,
            scratch.path(),
            "check",
            limits,
            job,
            &mut self.spend,
            &self.process,
        )?;
        *cost += asked.cost;
        let verdicts = asked.payload.and_then(|p| verdicts_of(&p)).ok_or_else(|| {
            NoAnswer::Session(format!(
                "the checker session gave no usable answer{}",
                asked.why
            ))
        })?;
        Ok(Answers { proposed, verdicts })
    }

    /// Rules on the answers and writes the digest, then the state; `None` when either could not be written.
    fn apply(&self, state: &DigestState, answers: &Answers) -> Step<Option<Ruled>> {
        let mut ruled = decide(
            self.works,
            &answers.proposed,
            &answers.verdicts,
            self.stored,
            state,
        )
        .map_err(unhashable)?;
        (ruled.digest, ruled.state) =
            pruned(&ruled.digest, &ruled.state, self.topics).map_err(unhashable)?;
        ruled.state.clear_failures();
        interrupt::check().map_err(|e| PyError::new("KeyboardInterrupt", e.to_string()))?;
        if self.params.apply
            && (write_digest(self.data, &ruled.digest).is_err()
                || write_state(self.folder, &ruled.state).is_err())
        {
            return Ok(None);
        }
        Ok(Some(ruled))
    }

    /// The counts of an applied ruling, and the sheet.
    fn report(&self, ruled: &Ruled, answers: &Answers, result: &mut Outcome) {
        result.counts = ruled.counts;
        if !self.params.apply {
            // a dry run reports nothing as written
            result.counts.headings_written = 0;
            result.counts.lines_written = 0;
        }
        let Some(path) = &self.params.sheet else {
            return;
        };
        let text = sheet::Sheet {
            proposed: &answers.proposed,
            verdicts: &answers.verdicts,
            digest: &ruled.digest,
            apply: self.params.apply,
        }
        .text(self.works);
        // the run is done: a sheet that cannot be written must not turn it into a failed step
        if write_private(path, text.as_bytes()).is_err() {
            result.stopped = Some("the sheet could not be written".to_owned());
        }
    }
}
