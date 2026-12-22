//! One capture window (`run_window_of`): the extract, the session, the candidates it kept, the result file and,
//! with `--write`, their application.

use super::NAME;
use super::apply::{self, Applier};
use super::cli::Args;
use crate::driver::env::{sibling_mem, without_session_vars};
use crate::driver::{EXIT_USAGE, paths, session};
use mem_core::capture::context::{self, Places};
use mem_core::capture::extract::{Extract, MARKER};
use mem_core::capture::prompt::{
    PARENT_LINE, Recorded, config_dir, listed, rules_text, session_cmd,
};
use mem_core::capture::{PART_SIZE, counts, extract_path, parts, validate};
use mem_core::config::{Env, expand_user, local_time};
use mem_core::files::{is_link, resolve};
use mem_core::headless::{self, RunError};
use mem_core::memories::locations::Locations;
use mem_core::platform::{executables, files, interrupt, sandbox, text_mode};
use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::py::json::value::{PyValue, parse_value_state};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SESSION_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_CANDIDATES_BYTES: u64 = 1_000_000;
const MIN_OWNER_LINES: usize = 3;
/// A window this long is read with fewer owner lines: autonomous work (ADR 0049 of Agent-Skills).
const MIN_TAIL_CHARS: usize = 10_000;
pub(super) const NO_CLAUDE: &str = "no claude binary (--claude, CLAUDE_CODE_EXECPATH or PATH)";
const EXIT_FAILED: i32 = 1;

/// The resolved request of one window.
struct Trial<'a> {
    args: &'a Args,
    transcript: PathBuf,
    project: PathBuf,
    vars: HashMap<String, String>,
    places: Places,
    recorded: Recorded,
    /// `mem` beside this binary; `None` without one (then no `--write`).
    mem: Option<PathBuf>,
}

/// The result file, filled as the window runs.
#[derive(Default)]
struct Report {
    last: usize,
    cost: Option<f64>,
    modeled: bool,
    text: String,
    skipped: usize,
    more: bool,
    rules_chars: usize,
    rules_cut: bool,
    candidates: Vec<PyValue>,
    dropped: Vec<PyValue>,
    reason: Option<String>,
    written: Option<Vec<apply::Row>>,
}

/// An interrupt: the signal that ends the run.
struct Stopped(i32);

fn stopped() -> Result<(), Stopped> {
    interrupt::requested().map_or(Ok(()), |signal| Err(Stopped(signal)))
}

fn int(n: usize) -> PyValue {
    PyValue::Int(i128::try_from(n).unwrap_or(i128::MAX))
}

fn dict(pairs: Vec<(&str, PyValue)>) -> PyValue {
    PyValue::Dict(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn string(value: &str) -> PyValue {
    PyValue::Str(value.to_owned())
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn say(message: &str) {
    text_mode::write_stderr(&format!("{NAME}: {message}\n"));
}

/// The system's words for an I/O error (`strerror`).
fn words(error: &std::io::Error) -> String {
    let text = error.to_string();
    text.split(" (os error").next().unwrap_or(&text).to_owned()
}

/// The environment `vars` names, as the code that takes an [`Env`] reads it.
fn env_of(vars: &HashMap<String, String>) -> Env {
    Env::from_pairs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))
}

/// The folder `--project` names (else the current one), resolved.
fn given_folder(args: &Args, env: &Env) -> Option<PathBuf> {
    let raw = args.project.as_deref().filter(|p| !p.is_empty());
    let given = expand_user(raw.unwrap_or("."), env).ok()?;
    Some(resolve(&std::path::absolute(&given).unwrap_or(given)))
}

/// The project of `given`; an explicit `--project` wins over the caller's `MEM_PROJECT`.
fn project_of(args: &Args, given: PathBuf, vars: &HashMap<String, String>) -> Option<PathBuf> {
    let mut lookup = vars.clone();
    if args.project.is_some() {
        lookup.remove("MEM_PROJECT");
    }
    let lookup = env_of(&lookup);
    let found = Locations::new(&lookup, sandbox::active(&lookup))
        .and_then(|found| found.project_root(&given, None))
        .ok()?;
    Some(found.unwrap_or(given))
}

/// How one window ended: what `auto` counts and saves.
pub(super) struct Ran {
    pub code: i32,
    pub first: usize,
    pub last: usize,
    pub modeled: bool,
    pub cost: Option<f64>,
    pub more: bool,
    pub reason: Option<String>,
    pub kept: usize,
    pub dropped: usize,
    /// Outcome and reason of each candidate applied.
    pub rows: Vec<(&'static str, Option<String>)>,
}

pub(super) enum End {
    Ran(Ran),
    /// The signal that ends the run.
    Stopped(i32),
}

impl Ran {
    fn of(code: i32, since: usize, report: Report) -> Self {
        Self {
            code,
            first: since.saturating_add(1),
            last: report.last,
            modeled: report.modeled,
            cost: report.cost,
            more: report.more,
            reason: report.reason,
            kept: report.candidates.len(),
            dropped: report.dropped.len(),
            rows: report
                .written
                .unwrap_or_default()
                .into_iter()
                .map(|row| (row.applied.outcome, row.applied.reason))
                .collect(),
        }
    }

    /// A window refused before the transcript was read.
    fn refused(args: &Args, code: i32, why: String) -> End {
        say(&why);
        let report = Report {
            last: args.since_line,
            reason: Some(why),
            ..Report::default()
        };
        End::Ran(Self::of(code, args.since_line, report))
    }
}

/// The exit code of the run, or `None` when Python must answer (decided before anything is written).
pub(super) fn run(args: &Args, env: &Env, vars: HashMap<String, String>) -> Option<i32> {
    Some(match window(args, env, vars)? {
        End::Ran(ran) => ran.code,
        End::Stopped(signal) => 128 + signal,
    })
}

/// One window (`run_window_of`); `None` as for [`run`].
pub(super) fn window(args: &Args, env: &Env, vars: HashMap<String, String>) -> Option<End> {
    let transcript = expand_user(&args.transcript, env).ok()?;
    let given = given_folder(args, env)?;
    if args.project.is_some() && !given.is_dir() {
        let why = format!("--project is not a folder: {}", name_of(&given));
        return Some(Ran::refused(args, EXIT_USAGE, why));
    }
    let project = project_of(args, given, &vars)?;
    // looked for before the session is paid for
    let mem = sibling_mem();
    if args.write && mem.is_none() {
        let why = "cannot find the mem binary beside this one".to_owned();
        return Some(Ran::refused(args, EXIT_FAILED, why));
    }
    let out = expand_user(&args.out, env).ok()?;
    if let Some(refusal) = out_refusal(&out, args.allow_out_in_repo) {
        return Some(Ran::refused(args, EXIT_FAILED, refusal));
    }
    let mut named = vars.clone();
    named.insert(
        "MEM_PROJECT".to_owned(),
        project.to_string_lossy().into_owned(),
    );
    let today = local_time(crate::driver::jobs::now(), "%Y-%m-%d")?;
    let found = context::capture_project(&env_of(&named), &project, &today);
    if matches!(found, Ok(context::Project::Unreachable)) {
        let why = "the project's linked memory folder cannot be reached".to_owned();
        return Some(Ran::refused(args, EXIT_FAILED, why));
    }
    let (places, recorded) = context::gather(&env_of(&named), &project, &today).ok()?;
    let trial = Trial {
        args,
        transcript,
        project,
        vars,
        places,
        recorded,
        mem,
    };
    interrupt::install();
    let mut report = Report {
        last: args.since_line,
        ..Report::default()
    };
    Some(match read_window(&trial, env, &mut report) {
        Ok(code) => {
            let code = finish(&trial, &report, &out, code);
            End::Ran(Ran::of(code, args.since_line, report))
        }
        Err(Stopped(signal)) => End::Stopped(signal),
    })
}

fn parent_of(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn out_refusal(out: &Path, allow_in_repo: bool) -> Option<String> {
    let parent = parent_of(out);
    let resolved = resolve(&std::path::absolute(parent).unwrap_or_else(|_| parent.to_owned()));
    if let Some(repo) = paths::repo_above(&resolved).filter(|_| !allow_in_repo) {
        return Some(format!(
            "--out is inside a repository ({}); the result holds session text",
            repo.display()
        ));
    }
    is_link(out).then(|| "--out is a symlink; refusing to write through it".to_owned())
}

pub(super) fn claude_of(given: Option<&str>, env: &Env) -> Option<String> {
    given
        .map(str::to_owned)
        .or_else(|| env.get("CLAUDE_CODE_EXECPATH").map(str::to_owned))
        .or_else(|| executables::resolve("claude", env.get("PATH"), true))
        .filter(|claude| !claude.is_empty())
}

/// Extract the window and run the session on it; the exit code.
fn read_window(trial: &Trial, env: &Env, report: &mut Report) -> Result<i32, Stopped> {
    let failed = |report: &mut Report, why: String| {
        report.reason = Some(why);
        Ok(EXIT_FAILED)
    };
    if !trial.transcript.is_file() {
        let why = format!("no transcript at {}", name_of(&trial.transcript));
        return failed(report, why);
    }
    let found = extract_path(&trial.transcript, trial.args.since_line, trial.args.forward);
    let Extract {
        text,
        last,
        skipped,
        more,
    } = match found {
        Ok(found) => found,
        Err(error) => {
            let why = format!("cannot read the transcript: {}", words(&error));
            return failed(report, why);
        }
    };
    (report.text, report.last, report.skipped, report.more) = (text, last, skipped, more);
    let owner = counts(&report.text)
        .iter()
        .find(|(kind, _)| *kind == "OWNER")
        .map_or(0, |(_, n)| *n);
    if owner < MIN_OWNER_LINES && report.text.chars().count() < MIN_TAIL_CHARS {
        report.reason = Some("too short".to_owned());
        return Ok(0);
    }
    let Some(claude) = claude_of(trial.args.claude.as_deref(), env) else {
        return failed(report, NO_CLAUDE.to_owned());
    };
    let made = tempfile::Builder::new().prefix("mem-capture-").tempdir();
    let root = match made.and_then(|dir| files::private_dir(dir.path()).map(|()| dir)) {
        Ok(dir) => dir,
        Err(error) => {
            let why = format!("cannot make the work folder: {}", words(&error));
            return failed(report, why);
        }
    };
    let ended = session_in(root.path(), trial, env, &claude, report);
    if trial.args.keep_work {
        say(&format!("work folder kept at {}", root.keep().display()));
    }
    ended
}

/// The files the session reads, and its settings (no hook of the session may run anything).
fn write_work(
    root: &Path,
    work: &Path,
    trial: &Trial,
    env: &Env,
    report: &mut Report,
) -> std::io::Result<PathBuf> {
    for (number, piece) in parts(&report.text, PART_SIZE).iter().enumerate() {
        let name = format!("extract-{}.txt", number + 1);
        paths::write_private(&work.join(name), &format!("{piece}\n"))?;
    }
    let lines: String = listed(&trial.recorded.lines)
        .iter()
        .map(|line| [line.as_str(), "\n"].concat())
        .collect();
    paths::write_private(&work.join("recorded.txt"), &lines)?;
    let (rules, cut) = if trial.args.no_rules {
        (String::new(), false)
    } else {
        rules_text(&trial.project, config_dir(env).as_deref())
    };
    paths::write_private(&work.join("rules.txt"), &rules)?;
    (report.rules_chars, report.rules_cut) = (rules.chars().count(), cut);
    let settings = root.join("settings.json");
    paths::write_private(&settings, r#"{"disableAllHooks": true}"#)?;
    Ok(settings)
}

fn session_in(
    root: &Path,
    trial: &Trial,
    env: &Env,
    claude: &str,
    report: &mut Report,
) -> Result<i32, Stopped> {
    let work = root.join("work");
    let written = paths::make_private_dir(&work)
        .map_err(|error| error.message)
        .and_then(|()| write_work(root, &work, trial, env, report).map_err(|error| words(&error)));
    let settings = match written {
        Ok(settings) => settings,
        Err(why) => {
            report.reason = Some(format!("cannot write the work folder: {why}"));
            return Ok(EXIT_FAILED);
        }
    };
    // the prompt and the permission rules name the path the session sees (macOS /var is a link)
    let seen = resolve(&work);
    let cmd = session_cmd(
        claude,
        &seen,
        &settings,
        &trial.args.model,
        trial.args.budget,
    );
    stopped()?;
    report.reason = model_session(&cmd, &work, trial, claude, report);
    stopped()?;
    if report.reason.is_some() {
        return Ok(EXIT_FAILED);
    }
    match read_candidates(&work.join("candidates.json")) {
        Ok(rows) => keep(&rows, trial, report).map(|()| 0),
        Err(why) => {
            report.reason = Some(why.to_owned());
            Ok(EXIT_FAILED)
        }
    }
}

/// Run the session; fill `modeled` and `cost`; the reason it failed, else `None`.
fn model_session(
    cmd: &[String],
    work: &Path,
    trial: &Trial,
    claude: &str,
    report: &mut Report,
) -> Option<String> {
    let mut vars = trial.vars.clone();
    without_session_vars(&mut vars);
    executables::harden_env(&mut vars);
    let raw = match session::raw(cmd, work, &vars, SESSION_TIMEOUT) {
        Ok(raw) => raw,
        Err(RunError::Io(error)) => {
            return Some(format!("cannot start claude ({claude}): {}", words(&error)));
        }
        Err(RunError::Decode(_)) => String::new(),
    };
    report.modeled = true; // a model session ran, whatever its end
    let done = headless::parse(&raw).ok().filter(|done| done.has_result);
    let Some(done) = done else {
        return Some("the session ended without a cost report".to_owned());
    };
    report.cost = Some(done.cost);
    done.error.then(|| "the session failed".to_owned())
}

fn read_candidates(path: &Path) -> Result<PyValue, &'static str> {
    const INVALID: &str = "candidates.json is not valid JSON";
    if !path.is_file() {
        return Err("the session wrote no candidates.json");
    }
    let size = fs::metadata(path).map_err(|_| INVALID)?.len();
    if size > MAX_CANDIDATES_BYTES {
        return Err("candidates file too large");
    }
    let bytes = fs::read(path).map_err(|_| INVALID)?;
    let text = String::from_utf8(bytes).map_err(|_| INVALID)?;
    match parse_value_state(&text) {
        Ok(Some(rows @ PyValue::List(_))) => Ok(rows),
        Ok(Some(_)) => Err("candidates.json is not a JSON list"),
        _ => Err(INVALID),
    }
}

/// Validate the candidates and, with `--write`, apply the kept ones.
fn keep(rows: &PyValue, trial: &Trial, report: &mut Report) -> Result<(), Stopped> {
    let (parents, own): (Vec<_>, Vec<_>) = trial
        .recorded
        .lines
        .iter()
        .partition(|line| line.starts_with(PARENT_LINE));
    let claims = |lines: Vec<&String>| -> Vec<String> {
        lines
            .iter()
            .filter_map(|line| line.split_once('\t'))
            .map(|(_, claim)| claim.to_owned())
            .collect()
    };
    let (kept, dropped) = validate(
        rows,
        &report.text,
        &claims(own),
        &trial.recorded.handles,
        &claims(parents),
    );
    report.candidates = kept
        .iter()
        .map(|item| {
            dict(vec![
                ("kind", string(&item.kind)),
                ("signal", string(&item.signal)),
                ("reach", string(&item.reach)),
                ("weight", string(&item.weight)),
                ("form", string(&item.form)),
                ("claim", string(&item.claim)),
                ("context", string(&item.context)),
                ("evidence", string(&item.evidence)),
                (
                    "same_as",
                    item.same_as.as_deref().map_or(PyValue::Null, string),
                ),
            ])
        })
        .collect();
    report.dropped = dropped
        .into_iter()
        .map(|each| {
            dict(vec![
                ("candidate", each.candidate),
                ("reason", string(each.reason)),
            ])
        })
        .collect();
    if trial.args.write {
        let applier = Applier::new(
            trial.mem.as_deref(),
            &trial.transcript,
            &trial.project,
            &trial.places,
            trial.vars.clone(),
            // taken here: the session may have crossed midnight
            &local_time(crate::driver::jobs::now(), "%Y-%m-%d").unwrap_or_default(),
        );
        let mut rows = Vec::new();
        for item in &kept {
            stopped()?;
            rows.push(applier.apply(item));
            stopped()?;
        }
        report.written = Some(rows);
    }
    Ok(())
}

impl Report {
    fn extract(&self) -> PyValue {
        let kinds = counts(&self.text)
            .into_iter()
            .map(|(kind, n)| (kind.to_owned(), int(n)))
            .collect();
        let pieces = if self.text.is_empty() {
            0
        } else {
            parts(&self.text, PART_SIZE).len()
        };
        dict(vec![
            ("chars", int(self.text.chars().count())),
            ("cut", PyValue::Bool(self.text.starts_with(MARKER))),
            ("parts", int(pieces)),
            ("skipped", int(self.skipped)),
            ("more", PyValue::Bool(self.more)),
            ("lines", PyValue::Dict(kinds)),
            ("rules_chars", int(self.rules_chars)),
            ("rules_cut", PyValue::Bool(self.rules_cut)),
        ])
    }

    /// The result file, in Python's key order.
    fn value(&self, trial: &Trial) -> PyValue {
        let first = int(trial.args.since_line.saturating_add(1));
        let mut pairs = vec![
            ("transcript", string(&name_of(&trial.transcript))),
            ("lines", PyValue::List(vec![first, int(self.last)])),
            ("model", string(&trial.args.model)),
            ("cost", self.cost.map_or(PyValue::Null, PyValue::Float)),
            ("modeled", PyValue::Bool(self.modeled)),
            ("extract", self.extract()),
            ("candidates", PyValue::List(self.candidates.clone())),
            ("dropped", PyValue::List(self.dropped.clone())),
            (
                "reason",
                self.reason.as_deref().map_or(PyValue::Null, string),
            ),
            ("project", string(&name_of(&trial.project))),
        ];
        if let Some(rows) = &self.written {
            let rows = rows.iter().map(apply::Row::value).collect();
            pairs.push(("written", PyValue::List(rows)));
        }
        dict(pairs)
    }

    fn summary(&self, since: usize) -> String {
        let cost = self
            .cost
            .map_or_else(|| "unknown".to_owned(), |cost| format!("{cost:.3}"));
        let mut line = format!(
            "{NAME}: {} kept, {} dropped, lines {}-{}, cost {cost}",
            self.candidates.len(),
            self.dropped.len(),
            since.saturating_add(1),
            self.last
        );
        if let Some(rows) = &self.written {
            let of = |outcome: &str| rows.iter().filter(|r| r.applied.outcome == outcome).count();
            let (new, again, left) = (of("remembered"), of("sighting"), of("skipped"));
            line = format!("{line}, written {new} new, {again} sightings, {left} skipped");
        }
        line
    }
}

/// Write the result file and say how the window ended; the exit code.
fn finish(trial: &Trial, report: &Report, out: &Path, code: i32) -> i32 {
    let text = dumps_with(&report.value(trial), Mode::Utf8, Layout::indented(1)) + "\n";
    let written =
        files::private_dir(parent_of(out)).and_then(|()| paths::write_private(out, &text));
    if let Err(error) = written {
        say(&format!("cannot write {}: {}", name_of(out), words(&error)));
        return EXIT_FAILED;
    }
    if code != 0 {
        say(report.reason.as_deref().unwrap_or_default());
    } else if !trial.args.quiet {
        text_mode::write_stdout(&format!("{}\n", report.summary(trial.args.since_line)));
    }
    code
}
