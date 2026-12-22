//! `run`: one pass from the gate to the saved state (`run.py::execute`, `save_done`; `cli.py::cmd_run`). Read, decide,
//! write: the pure steps are `mem_core::corroborate`, the sessions `judge`, the writes of the records `applier`.
//!
//! An interrupt ends the run where it is, as Python's `KeyboardInterrupt`: the journal holds what was applied, the
//! fingerprint is not saved, the lock is freed.

use super::applier::{Applier, Setup};
use super::ask::{StopError, interrupted};
use super::journal::{Journal, write_private};
use super::world::{Registry, World};
use super::{NAME, judge};
use crate::driver::{env as child, jobs, refuse};
use mem_core::config::{self, Env};
use mem_core::corroborate::{
    Ending, Judged, Lesson, Line, MAX_RETRIES, Pairs, Spend, actions, count_judgement, fingerprint,
    lesson_lines, marks_after, next_state, plan_report, refused_marks, skip_reason,
};
use mem_core::files::{io_error, resolve};
use mem_core::platform::executables;
use mem_core::platform::files;
use mem_core::platform::interrupt;
use mem_core::platform::safe_io;
use mem_core::platform::sandbox;
use mem_core::platform::text_mode::write_stdout;
use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::py::json::value::{PyValue, parse_value_wide};
use mem_core::py::{self, PyError};
use mem_core::runner::{self, Runner};
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const DEFAULT_BUDGET: f64 = 0.25;
const KEEP_RUNS: usize = 20;
const KEEP_RUN_AGE: Duration = Duration::from_hours(14 * 24);
/// A registry this run cannot read.
fn unreadable(detail: &str) -> StopError {
    StopError {
        short: "registry unreadable",
        detail: format!("registry: {detail}"),
    }
}

/// The characters of a failure that the status keeps.
const REASON_CAP: usize = 300;

/// The options of `run` as given.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Options {
    pub claude: Option<String>,
    pub runner: Option<String>,
    pub budget: Option<String>,
    pub groups: Option<OsString>,
    pub dry_run: bool,
    pub out: Option<OsString>,
}

/// Why a run ends early.
pub(super) enum Fail {
    Stop(StopError),
    Raised(PyError),
}

impl From<StopError> for Fail {
    fn from(error: StopError) -> Self {
        Self::Stop(error)
    }
}

impl From<PyError> for Fail {
    fn from(error: PyError) -> Self {
        Self::Raised(error)
    }
}

impl Fail {
    pub(super) fn io(path: &Path, error: &std::io::Error) -> Self {
        Self::Raised(io_error(path, error))
    }

    /// The fixed reason the line keeps and the text for the run's log.
    fn words(&self) -> (String, String) {
        match self {
            Self::Stop(stop) => (stop.short.to_owned(), stop.detail.clone()),
            Self::Raised(error) => (
                error.name.to_owned(),
                format!("{}: {}", error.name, error.message),
            ),
        }
    }
}

/// What the phases of one run share: its inputs, the line it builds and the run folder it logs to.
pub(super) struct Run<'a> {
    env: &'a Env,
    /// This process's environment, the `--runner` flag pinned.
    pub process: HashMap<String, String>,
    /// Empty when there is no claude binary.
    pub claude: String,
    pub budget: f64,
    pub line: Line,
    pub spend: Spend,
    cdir: PathBuf,
    /// A dry run's folder, in place of a run folder.
    scratch: Option<tempfile::TempDir>,
    folder: Option<PathBuf>,
    groups: Option<PathBuf>,
    /// `--out` of a dry run.
    out: Option<PathBuf>,
    start: f64,
    logged: bool,
    failed_reason: Option<String>,
}

fn append_line(folder: &Path, line: &str) {
    // a log that cannot be written never ends a run that is writing records
    let _ = jobs::append_log(folder, line);
}

impl Run<'_> {
    pub(super) fn log(&self, text: &str) {
        if let Some(folder) = &self.folder {
            append_line(folder, text);
        }
    }

    fn dry_run(&self) -> bool {
        self.out.is_some()
    }

    fn finish_log(&mut self) -> Result<(), Fail> {
        if self.dry_run() {
            return Ok(());
        }
        #[expect(clippy::cast_possible_truncation, reason = "a run's milliseconds")]
        let ms = ((jobs::now() - self.start) * 1000.0) as i64;
        self.line.ms = ms;
        files::private_dir(&self.cdir).map_err(|error| Fail::io(&self.cdir, &error))?;
        let path = self.cdir.join("log.jsonl");
        let text = PyValue::dumps_pairs(&self.line.entries(), Mode::Utf8);
        append_private(&path, &format!("{text}\n")).map_err(|error| Fail::io(&path, &error))?;
        self.logged = true;
        Ok(())
    }

    /// `save_done`: a failure stays in the status until `ack`.
    fn save_done(&self, failure: Option<&str>) -> Result<(), Fail> {
        if self.dry_run() {
            return Ok(());
        }
        let now = jobs::now();
        let log = self
            .folder
            .as_deref()
            .filter(|_| failure.is_some())
            .map(|folder| folder.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = |v: &str| PyValue::Str(v.to_owned());
        let state = if failure.is_some() { "failed" } else { "ok" };
        let mut end = vec![
            ("state", text(state)),
            ("finished", PyValue::Float(now)),
            ("cost", PyValue::Float(self.line.cost)),
            ("tokens", PyValue::Int(i128::from(self.line.tokens))),
            ("runner", text(self.line.runner)),
        ];
        if let Some(reason) = failure {
            if !log.is_empty() {
                end.push(("log", text(&log)));
            }
            let reason: String = reason.chars().take(REASON_CAP).collect();
            end.push((
                "failure",
                PyValue::Dict(vec![
                    ("at".to_owned(), PyValue::Float(now)),
                    ("reason".to_owned(), text(&reason)),
                    ("log".to_owned(), text(&log)),
                ]),
            ));
        }
        jobs::save_status(&self.cdir, end, false)?;
        Ok(())
    }

    fn make_folder(&mut self) -> Result<PathBuf, Fail> {
        let root = self.cdir.join("runs").join(format!(
            "{}-{}",
            jobs::clock("%Y%m%d-%H%M%S")?,
            std::process::id()
        ));
        files::private_dir(&root).map_err(|error| Fail::io(&root, &error))?;
        self.folder = Some(root.clone());
        Ok(root)
    }

    /// The folder this run writes to: the scratch folder of a dry run, else a new run folder and a `running` status.
    fn start_folder(&mut self) -> Result<PathBuf, Fail> {
        if let Some(scratch) = &self.scratch {
            return Ok(scratch.path().to_owned());
        }
        let root = self.make_folder()?;
        let running = vec![
            ("state", PyValue::Str("running".to_owned())),
            ("started", PyValue::Float(jobs::now())),
            ("finished", PyValue::Null),
            ("log", PyValue::Str(root.to_string_lossy().into_owned())),
        ];
        jobs::save_status(&self.cdir, running, false)?;
        Ok(root)
    }

    /// After the lock: a setting that names no runner fails the run naming its source.
    fn resolve_runner(&mut self) -> Result<(), Fail> {
        let file = config::config_line(self.env, "runner").unwrap_or_default();
        let of = |name: &str| self.process.get(name).map_or("", String::as_str);
        let chosen = runner::resolve(&[
            ("MEM_RUNNER", of("MEM_RUNNER")),
            ("the runner config file", &file),
            ("MEM_RUNNER_OPTION", of("MEM_RUNNER_OPTION")),
        ])
        .map_err(|error| StopError {
            short: "runner setting",
            detail: error.message,
        })?;
        self.spend.runner = chosen;
        self.line.runner = match chosen {
            Runner::Claude => "claude",
            Runner::Codex => "codex",
        };
        Ok(())
    }

    /// `seen.json`: empty when it is missing or no JSON object. One that cannot be read stops the pass: written anew
    /// it would lose the refusal marks.
    fn seen(&self) -> Result<Pairs, Fail> {
        let text = match fs::read_to_string(self.cdir.join("seen.json")) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(StopError {
                    short: "seen.json unreadable",
                    detail: format!("seen.json: {error}"),
                }
                .into());
            }
        };
        match parse_value_wide(&text) {
            Ok(Some(PyValue::Dict(pairs))) => Ok(pairs),
            Ok(_) => Ok(Vec::new()),
            Err(beyond) => {
                Err(PyError::new("ValueError", format!("seen.json: {}", beyond.0)).into())
            }
        }
    }

    fn pass(&mut self) -> Result<(), Fail> {
        self.resolve_runner()?;
        let seen = self.seen()?;
        let marks = refused_marks(&seen);
        let env = self.env;
        let sandboxed = sandbox::active(env);
        let registry = Registry::read(env, sandboxed).map_err(unreadable)?;
        let today = config::today(env);
        let count = |run: &Self| {
            registry
                .count(env, sandboxed, &today, &|text| run.log(text))
                .map_err(unreadable)
        };
        let world = count(self)?;
        let lessons = world.lessons(env, &today);
        let before = fingerprint(&lessons);
        self.line.lessons = lessons.len();
        let always = self.groups.is_some() || self.dry_run();
        self.line.skipped = skip_reason(lessons.len(), always, &seen, &before);
        if self.line.skipped.is_some() {
            return self.finish_log();
        }
        let root = self.start_folder()?; // only a run that works gets a folder and a status
        let lines = judge::as_lines(&lesson_lines(&lessons));
        put(&root.join("lessons.txt"), &lines)?;
        let mut judged = match self.groups.clone() {
            Some(file) => judge::from_file(&file, &lessons),
            None => judge::from_sessions(self, &root, &lessons, &lines, &marks)?,
        };
        let refused = self.count(&mut judged);
        if let Some(out) = &self.out {
            let report = PyValue::Dict(plan_report(&judged, &lessons));
            let text = dumps_with(&report, Mode::Utf8, Layout::indented(1));
            return put(out, &format!("{text}\n"));
        }
        let refused = self.apply(&judged, refused, &lessons, &root, &world)?;
        interrupted()?;
        let after = count(self)?.lessons(env, &today);
        let (marks, marked) = marks_after(&marks, &lessons, &after, &refused);
        let end = Ending {
            failing: self.line.failed_actions > 0 || judged.incomplete,
            from_file: self.groups.is_some(),
            before: &before,
            after: &fingerprint(&after),
        };
        let (state, gave_up) = next_state(&seen, end);
        save_seen(&self.cdir, &root, marks, &marked, state)?;
        if gave_up {
            return Err(StopError {
                short: "gave up after repeated failures",
                detail: format!(
                    "gave up: {MAX_RETRIES} runs in a row on these lessons ended with a failed action or an \
                     unusable answer; the run folders hold the details"
                ),
            }
            .into());
        }
        self.save_done(None)?;
        self.finish_log()
    }

    /// Puts the counts of the sessions on the line and logs what was not applied.
    fn count(&mut self, judged: &mut Judged) -> BTreeSet<String> {
        let refused = count_judgement(&mut self.line, judged, self.groups.is_some());
        for why in judged.reasons.iter().chain(&judged.vreasons) {
            self.log(&format!("not applied: {why}"));
        }
        refused
    }

    /// Applies the kept groups one at a time; a group that raises counts as a failed action. The ids to mark as
    /// refused: the verifier's and the applier's, less those of a group that failed.
    fn apply(
        &mut self,
        judged: &Judged,
        refused: BTreeSet<String>,
        lessons: &[Lesson],
        root: &Path,
        world: &World,
    ) -> Result<BTreeSet<String>, Fail> {
        if judged.kept.is_empty() {
            return Ok(refused);
        }
        let Some(mem) = child::sibling_mem() else {
            return Err(StopError {
                short: "no mem",
                detail: "cannot find the mem binary beside this one".to_owned(),
            }
            .into());
        };
        let package = child::package_of(self.env).unwrap_or(child::Package::Absent);
        let env = child::child_env(self.process.clone(), package.parent());
        let log = |text: &str| append_line(root, text);
        let mut applier = Applier::new(Setup {
            journal: Journal::new(root),
            lessons,
            global: world.global.as_deref(),
            cwd: root,
            mem: &mem,
            env: &env,
            log: &log,
        });
        let mut failed: BTreeSet<String> = BTreeSet::new();
        for group in &judged.kept {
            let before = applier.counts.failed_actions;
            if let Err(error) = applier.apply(group, &actions(group, lessons)) {
                interrupted()?;
                log(&format!("group failed: {}: {}", error.name, error.message));
                applier.fail();
            }
            if applier.counts.failed_actions > before {
                failed.extend(group.ids.iter().cloned());
            }
        }
        let counts = applier.counts;
        self.line.written = counts.written;
        self.line.sightings = counts.sightings;
        self.line.links = counts.links;
        self.line.merges = counts.merges;
        self.line.refused = counts.refused;
        self.line.failed_actions = counts.failed_actions;
        self.line.cases = counts.cases;
        Ok(refused
            .union(&applier.refused_ids)
            .filter(|id| !failed.contains(*id))
            .cloned()
            .collect())
    }

    /// The reason goes to the line (a dry run) or to the files of the run.
    fn report(&mut self, fail: &Fail, locked: bool) {
        let (short, reason) = fail.words();
        self.line.failed = Some(short.clone());
        if self.dry_run() {
            self.failed_reason = Some(reason);
            return;
        }
        // the failure is already on the line: one that cannot be recorded changes nothing
        let _ = (|| {
            if self.folder.is_none() && locked {
                self.make_folder()?;
            }
            self.log(&format!("failed: {reason}"));
            self.save_done(Some(&short))?;
            if !self.logged {
                self.finish_log()?;
            }
            Ok::<(), Fail>(())
        })();
    }

    /// The run under its lock; `None` when an interrupt ended it.
    fn execute(&mut self) -> Option<i32> {
        let mut lock = None;
        let done = 'run: {
            if !self.dry_run() {
                match jobs::take_lock(&self.cdir) {
                    Err(error) => break 'run Err(Fail::Raised(error)),
                    Ok(None) => {
                        self.line.skipped = Some("another run holds the lock");
                        break 'run self.finish_log();
                    }
                    Ok(held) => lock = held,
                }
            }
            self.pass()
        };
        let signal = interrupt::requested();
        if let Err(fail) = &done
            && signal.is_none()
        {
            self.report(fail, lock.is_some());
        }
        if lock.is_some() {
            prune_runs(&self.cdir.join("runs"));
        }
        drop(lock);
        match signal {
            Some(signal) if done.is_err() => Some(interrupt::exit_code(signal)),
            _ => None,
        }
    }
}

fn put(path: &Path, text: &str) -> Result<(), Fail> {
    write_private(path, text.as_bytes()).map_err(|error| Fail::io(path, &error))
}

fn append_private(path: &Path, text: &str) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path)?, text.as_bytes())
}

/// The marks this run added (for `undo`), then `seen.json`.
fn save_seen(
    cdir: &Path,
    root: &Path,
    marks: Pairs,
    marked: &BTreeSet<String>,
    state: Pairs,
) -> Result<(), Fail> {
    let marked = marked.iter().cloned().map(PyValue::Str).collect();
    let added = [("marked".to_owned(), PyValue::List(marked))];
    put(
        &root.join("seen-added.json"),
        &PyValue::dumps_pairs(&added, Mode::AsciiSurrogateEscape),
    )?;
    let mut seen = vec![("refused".to_owned(), PyValue::Dict(marks))];
    seen.extend(state);
    let path = cdir.join("seen.json");
    let text = PyValue::dumps_pairs(&seen, Mode::AsciiSurrogateEscape);
    safe_io::replace_file(&path, text.as_bytes(), Some(0o600))
        .map_err(|error| Fail::io(&path, &error))
}

/// `capture.state.prune_runs`: run folders beyond the newest 20, and any older than 14 days, go.
fn prune_runs(runs: &Path) {
    let Ok(entries) = fs::read_dir(runs) else {
        return;
    };
    let mut folders: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    folders.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    for (index, (modified, folder)) in folders.into_iter().enumerate() {
        let old = modified.elapsed().is_ok_and(|age| age > KEEP_RUN_AGE);
        if index >= KEEP_RUNS || old {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// The nearest folder, `folder` or an ancestor, that holds an entry named `.git`.
fn repo_above(folder: &Path) -> Option<&Path> {
    folder
        .ancestors()
        .find(|at| fs::symlink_metadata(at.join(".git")).is_ok())
}

fn expanded(text: &std::ffi::OsStr, env: &Env) -> PathBuf {
    text.to_str()
        .and_then(|text| config::expand_user(text, env).ok())
        .unwrap_or_else(|| PathBuf::from(text))
}

/// The usage errors of `cmd_run`.
fn refused_form(options: &Options, env: &Env) -> Option<String> {
    let given = |v: &Option<OsString>| v.as_ref().is_some_and(|v| !v.is_empty());
    if options.dry_run && !given(&options.out) {
        return Some("--dry-run needs --out FILE".to_owned());
    }
    if given(&options.out) && !options.dry_run {
        return Some("--out goes with --dry-run".to_owned());
    }
    if options.dry_run && given(&options.groups) {
        return Some("--dry-run runs the sessions: it does not take --groups".to_owned());
    }
    let out = options.out.as_ref().filter(|_| options.dry_run)?;
    let resolved = resolve(&std::path::absolute(expanded(out, env)).ok()?);
    let repo = repo_above(resolved.parent()?)?;
    Some(format!(
        "--out is inside a repository ({}); the result holds memory text",
        repo.display()
    ))
}

fn claude_of(options: &Options, env: &Env) -> String {
    options
        .claude
        .clone()
        .or_else(|| {
            env.get("CLAUDE_CODE_EXECPATH")
                .map(str::to_owned)
                .filter(|named| !named.is_empty())
        })
        .or_else(|| executables::resolve("claude", Some(env.get_exact("PATH").unwrap_or("")), true))
        .unwrap_or_default()
}

fn budget_of(value: Option<&str>) -> f64 {
    value
        .and_then(py::float)
        .filter(|number| number.is_finite() && *number > 0.0)
        .unwrap_or(DEFAULT_BUDGET)
}

/// `cmd_run`: the exit code.
pub(super) fn command(cdir: PathBuf, options: &Options, env: &Env) -> i32 {
    if let Some(why) = refused_form(options, env) {
        return refuse(NAME, &why);
    }
    let Some(mut process) = child::process_vars() else {
        return refuse(NAME, "an environment variable is not UTF-8");
    };
    if let Some(flag) = &options.runner {
        process.insert("MEM_RUNNER".to_owned(), flag.clone());
    }
    interrupt::install();
    let out = options
        .out
        .clone()
        .filter(|_| options.dry_run)
        .map(PathBuf::from);
    let scratch = match out.is_some().then(|| {
        tempfile::Builder::new()
            .prefix("mem-corroborate-")
            .tempdir()
    }) {
        Some(Err(error)) => return refuse(NAME, &format!("no temporary folder: {error}")),
        made => made.and_then(Result::ok),
    };
    let mut run = Run {
        env,
        process,
        claude: claude_of(options, env),
        budget: budget_of(options.budget.as_deref()),
        line: Line {
            t: mem_core::usage::utc_now().replace('Z', "+00:00"),
            runner: "claude",
            ..Line::default()
        },
        spend: Spend::new(Runner::Claude),
        cdir,
        scratch,
        folder: None,
        groups: options
            .groups
            .as_ref()
            .filter(|groups| !groups.is_empty())
            .map(|groups| expanded(groups, env)),
        out,
        start: jobs::now(),
        logged: false,
        failed_reason: None,
    };
    if let Some(code) = run.execute() {
        return code;
    }
    let text = match &run.failed_reason {
        Some(reason) => format!("{NAME}: failed: {reason}"),
        None => run.line.summary(),
    };
    write_stdout(&format!("{text}\n"));
    i32::from(run.line.failed.is_some())
}
