//! `mem-capture sweep` (`capture/sweep.py`): the idle Claude transcripts and Codex rollouts of the current project
//! that no hook captured, and one `auto` run for each.

use super::Host;
use super::auto::{self, Request, Stopped, count_lines, log_unusable, usable_path};
use crate::driver::jobs::{self, RunLock};
use crate::driver::{Step, os};
use mem_core::capture::background::{self as rules, LogLine};
use mem_core::capture::context::Project;
use mem_core::capture::state::{self, ExclusionRegistryError};
use mem_core::config::{expand_user, local_time};
use mem_core::files::resolve;
use mem_core::platform::{files, interrupt};
use mem_core::py::PyError;
use mem_core::py::json::value::{PyValue, parse_value_state};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufRead as _, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const EXCLUSIONS: &str = "ExclusionRegistryError";

/// An idle transcript that may hold text no hook captured.
struct Found {
    modified: f64,
    size: u64,
    item: PathBuf,
}

/// What the starting session's transcript says about the sweep.
struct Setup {
    codex: bool,
    project: Option<PathBuf>,
    found: Vec<Found>,
}

/// Why a sweep ends early.
enum Halt {
    Stopped(i32),
    Failed(PyError),
}

impl From<PyError> for Halt {
    fn from(error: PyError) -> Self {
        Self::Failed(error)
    }
}

/// `sweep` from a session start: always quiet. Only a registry that cannot be read is recorded.
pub(super) fn hook(host: &Host, input: &[u8]) -> i32 {
    let hook = std::str::from_utf8(input)
        .ok()
        .and_then(|text| parse_value_state(text).ok().flatten())
        .unwrap_or_else(|| PyValue::Dict(Vec::new()));
    let Some(transcript) =
        usable_path(&hook, "transcript_path", host.env).filter(|path| parent_of(path).is_dir())
    else {
        let reason = "hook input: no JSON with a transcript_path in an existing folder";
        log_unusable(&host.data, "sweep-input", reason);
        return 0;
    };
    interrupt::install();
    match sweep(host, &transcript, &hook) {
        Err(Halt::Stopped(signal)) => return interrupt::exit_code(signal),
        Err(Halt::Failed(error)) if error.name == EXCLUSIONS => record_failure(host, &error),
        // quiet for the session that starts, not for the log
        Err(Halt::Failed(error)) => {
            let why = rules::without_paths(&error.text());
            log_unusable(&host.data, "sweep", &format!("the sweep failed: {why}"));
        }
        Ok(()) => {}
    }
    0
}

fn record_failure(host: &Host, error: &PyError) {
    let now = PyValue::Float(jobs::now());
    let failure = vec![
        ("at".to_owned(), now.clone()),
        ("reason".to_owned(), PyValue::Str(error.message.clone())),
    ];
    let _ = jobs::save_status(
        &state::capture_dir(&host.data),
        vec![
            ("state", PyValue::Str("failed".to_owned())),
            ("finished", now),
            ("failure", PyValue::Dict(failure)),
        ],
        false,
    );
}

fn excluded(host: &Host, path: &Path) -> Step<bool> {
    state::is_excluded(&host.data, path).map_err(|ExclusionRegistryError| {
        PyError::new(
            EXCLUSIONS,
            "capture exclusion registry is unreadable or invalid",
        )
    })
}

fn parent_of(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn sweep(host: &Host, transcript: &Path, hook: &PyValue) -> Result<(), Halt> {
    let now = jobs::now();
    let Some(setup) = start(host, transcript, hook, now)? else {
        return Ok(());
    };
    examine(host, now, &setup)
}

/// The capture lock of one step; `None` while a capture holds it.
fn lock(host: &Host) -> Step<Option<RunLock>> {
    jobs::take_lock(&state::capture_dir(&host.data))
}

fn start(host: &Host, transcript: &Path, hook: &PyValue, now: f64) -> Step<Option<Setup>> {
    let Some(_lock) = lock(host)? else {
        return Ok(None);
    };
    let (codex, project) = if excluded(host, transcript)? {
        // the excluded transcript is not read: the hook's folder names the project
        let codex = rules::codex_root(transcript).is_some();
        let cwd = codex.then(|| usable_cwd(host, hook)).flatten();
        (codex, cwd.and_then(|cwd| project_root(host, &cwd)))
    } else {
        let codex = is_codex_rollout(transcript);
        let cwd = if codex {
            first_cwd(host, transcript)?
        } else {
            None
        };
        (codex, cwd.and_then(|cwd| project_root(host, &cwd)))
    };
    let found = idle_sessions(transcript, now, codex)?;
    Ok(Some(Setup {
        codex,
        project,
        found,
    }))
}

fn usable_cwd(host: &Host, hook: &PyValue) -> Option<PathBuf> {
    match hook.get("cwd") {
        Some(PyValue::Str(text)) if !files::is_remote_or_device_path(text) => {
            expand_user(text, host.env).ok()
        }
        _ => None,
    }
}

/// The project of an existing folder; `None` without one or for what this port cannot read.
fn project_root(host: &Host, cwd: &Path) -> Option<PathBuf> {
    if !cwd.is_dir() {
        return None;
    }
    let env = host.env;
    mem_core::memories::locations::Locations::new(env, mem_core::platform::sandbox::active(env))
        .and_then(|found| found.project_root(&resolve(cwd), None))
        .ok()
        .flatten()
}

/// The first line, empty when unreadable or longer than the limit.
fn first_line(path: &Path) -> String {
    let mut raw = Vec::new();
    let read = File::open(path).and_then(|file| {
        BufReader::new(file.take(rules::FIRST_LINE_LIMIT + 1)).read_until(b'\n', &mut raw)
    });
    if read.is_err() || raw.len() as u64 > rules::FIRST_LINE_LIMIT {
        return String::new();
    }
    String::from_utf8_lossy(&raw).into_owned()
}

/// A Codex rollout sits in a day folder and starts with `session_meta`; a Claude path is decided with no read.
fn is_codex_rollout(path: &Path) -> bool {
    if rules::codex_root(path).is_none() {
        return false;
    }
    let line = first_line(path);
    // a rollout whose first line is not written yet is still Codex's
    mem_core::capture::codex::is_rollout(&line) || mem_core::py::strip(&line).is_empty()
}

/// The first `cwd` that is an existing folder among the first lines of a transcript.
fn first_cwd(host: &Host, path: &Path) -> Step<Option<PathBuf>> {
    let mut reader = BufReader::new(File::open(path).map_err(os(path))?);
    let mut line = Vec::new();
    for _ in 0..rules::CWD_SCAN_LINES {
        line.clear();
        if reader.read_until(b'\n', &mut line).map_err(os(path))? == 0 {
            break;
        }
        let folder = rules::cwd_value(&line)
            .filter(|value| !files::is_remote_or_device_path(value))
            .and_then(|value| expand_user(&value, host.env).ok())
            .filter(|folder| folder.is_dir());
        if folder.is_some() {
            return Ok(folder);
        }
    }
    Ok(None)
}

/// The folders that hold the candidates: for a Codex rollout, today's day folder and the days before it that a
/// sweep still takes, else the transcript's own folder.
fn sweep_folders(transcript: &Path, now: f64, codex: bool) -> Vec<PathBuf> {
    let Some(root) = rules::codex_root(transcript).filter(|_| codex) else {
        return vec![parent_of(transcript).to_path_buf()];
    };
    let clock: Vec<f64> = local_time(now, "%H %M")
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|part| part.parse().ok())
        .collect();
    // local noon: a whole number of days before it stays in its day across a clock change
    let noon = now - clock.first().unwrap_or(&12.0) * 3600.0 - clock.get(1).unwrap_or(&0.0) * 60.0
        + 43_200.0;
    (0..=rules::SWEEP_MAX_AGE_DAYS)
        .filter_map(|n| local_time(noon - f64::from(n) * 86_400.0, "%Y/%m/%d"))
        .map(|day| {
            day.split('/')
                .fold(root.clone(), |path, part| path.join(part))
        })
        .collect()
}

/// The other transcripts of the folders that are idle and not too old, newest first.
fn idle_sessions(transcript: &Path, now: f64, codex: bool) -> Step<Vec<Found>> {
    let mut found = Vec::new();
    for folder in sweep_folders(transcript, now, codex) {
        if !folder.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&folder).map_err(os(&folder))? {
            let item = entry.map_err(os(&folder))?.path();
            if item.extension() != Some(OsStr::new("jsonl"))
                || !item.is_file()
                || item.file_stem() == transcript.file_stem()
            {
                continue;
            }
            let info = fs::metadata(&item).map_err(os(&item))?;
            let modified = info
                .modified()
                .ok()
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0.0, |since| since.as_secs_f64());
            if rules::sweepable(now - modified) {
                found.push(Found {
                    modified,
                    size: info.len(),
                    item,
                });
            }
        }
    }
    found.sort_by(|a, b| b.modified.total_cmp(&a.modified));
    Ok(found)
}

fn stem(item: &Path) -> String {
    item.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// False for a file unchanged since its last sweep and, on Codex, for another project's or a subagent's rollout:
/// neither counts as an examination. A rollout that is not an owner thread stays so while unchanged, so its size is
/// remembered; another project's is not (that project's own start must still take it).
fn to_examine(host: &Host, file: &Found, setup: &Setup) -> Step<bool> {
    let session = stem(&file.item);
    if state::swept_size(&host.data, &session).map_err(unread)? == Some(file.size) {
        return Ok(false);
    }
    if !setup.codex {
        return Ok(true);
    }
    let Some(meta) = rules::rollout_meta(&first_line(&file.item)) else {
        return Ok(false);
    };
    if !rules::owner_thread(&meta) {
        state::save_swept_size(&host.data, &session, file.size, jobs::now())?;
        return Ok(false);
    }
    let theirs = usable_cwd(host, &meta)
        .filter(|cwd| !cwd.as_os_str().is_empty())
        .and_then(|cwd| project_root(host, &cwd));
    Ok(setup.project.is_some() && theirs == setup.project)
}

/// What to do with a session that has lines left to read.
enum Candidate {
    /// Nothing to read, or nowhere to record it: its size is remembered.
    Done,
    /// This port cannot read its project (why): logged and left as it is.
    Leave(String),
    Run(PathBuf, Project),
}

fn candidate(host: &Host, item: &Path) -> Step<Candidate> {
    let saved = state::read_session(&host.data, &stem(item)).map_err(unread)?;
    if count_lines(item)? <= saved.offset {
        return Ok(Candidate::Done);
    }
    let Some(cwd) = first_cwd(host, item)? else {
        return Ok(Candidate::Done);
    };
    Ok(match auto::project_of(host, &cwd) {
        Err(why) => Candidate::Leave(why),
        Ok(project @ Project::Ready(_)) => Candidate::Run(item.to_path_buf(), project),
        Ok(_) => Candidate::Done,
    })
}

fn unread(why: String) -> PyError {
    PyError::new("OSError", why)
}

/// One log line for a session the sweep cannot read, with the reason and no path.
fn log_left(data: &Path, session: &str, why: &str) {
    let text = |t: String| PyValue::Str(t);
    let reason = rules::without_paths(why);
    let line = PyValue::Dict(vec![
        ("t".to_owned(), text(state::utc_stamp(jobs::now()))),
        ("trigger".to_owned(), text("sweep".to_owned())),
        ("session".to_owned(), text(session.to_owned())),
        ("skipped".to_owned(), text(reason)),
    ]);
    let _ = jobs::append_json_line(&state::capture_dir(data), &line);
}

/// Record what a sweep run settled; whether it started a model session.
fn note_run(host: &Host, now: f64, file: &Found, run: &LogLine) -> Step<bool> {
    if run.windows == 0 {
        // nothing was read (lock held, no memory folder): a later start may
        return Ok(false);
    }
    if run.modeled {
        state::note_sweep(&host.data, now)?;
    }
    if run.failed.is_none() && !run.more {
        // read to the end; otherwise a later start continues or retries
        state::save_swept_size(&host.data, &stem(&file.item), file.size, jobs::now())?;
    }
    Ok(run.modeled)
}

fn examine(host: &Host, now: f64, setup: &Setup) -> Result<(), Halt> {
    let (mut examined, mut used) = (0, 0);
    for file in &setup.found {
        let today = match state::sweeps_today(&host.data, now) {
            Ok(today) => today,
            // the day's cap on paid sweeps is unknown: none today
            Err(why) => {
                log_unusable(&host.data, "sweep", &format!("no sweep: {why}"));
                break;
            }
        };
        if rules::sweep_limit_reached(used, examined, today) {
            break;
        }
        if let Some(signal) = interrupt::requested() {
            return Err(Halt::Stopped(signal));
        }
        let next = {
            let Some(_lock) = lock(host)? else {
                return Ok(());
            };
            if excluded(host, &file.item)? {
                continue;
            }
            if let Err(why) = state::read_session(&host.data, &stem(&file.item)) {
                log_left(&host.data, &stem(&file.item), &why);
                continue;
            }
            if !to_examine(host, file, setup)? {
                continue;
            }
            let next = candidate(host, &file.item)?;
            if matches!(next, Candidate::Done) {
                state::save_swept_size(&host.data, &stem(&file.item), file.size, jobs::now())?;
            }
            next
        };
        if let Candidate::Leave(why) = &next {
            // not an examination: it must not keep the older sessions out of reach
            let why = format!("cannot read the project: {why}");
            log_left(&host.data, &stem(&file.item), &why);
            continue;
        }
        examined += 1;
        if let Candidate::Run(item, project) = next {
            let request = Request {
                trigger: "sweep",
                transcript: &item,
                project,
                lock_wait: rules::SWEEP_LOCK_WAIT_SECONDS,
            };
            let run = auto::run(host, &request).map_err(|Stopped(signal)| Halt::Stopped(signal))?;
            used += u64::from(note_run(host, now, file, &run)?);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Found, Host, Setup, examine, hook};
    use mem_core::config::Env;
    use std::collections::HashMap;

    #[test]
    fn an_unusable_sweep_count_stops_the_sweep_and_is_named_in_the_log() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        std::fs::create_dir_all(data.join("capture/sweep-day.json")).unwrap();
        let env = Env::from_pairs([("HOME", "/nowhere")]);
        let host = Host {
            env: &env,
            vars: HashMap::new(),
            data: data.clone(),
            claude: None,
        };
        let setup = Setup {
            codex: false,
            project: None,
            found: vec![Found {
                modified: 0.0,
                size: 1,
                item: temp.path().join("s.jsonl"),
            }],
        };
        assert!(examine(&host, 0.0, &setup).is_ok());
        let log = std::fs::read_to_string(data.join("capture/log.jsonl")).unwrap();
        assert!(
            log.contains("no sweep: sweep-day.json cannot be read"),
            "{log}"
        );
    }

    #[test]
    fn a_sweep_that_fails_is_logged() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        // a folder where the lock file is: the sweep cannot start
        std::fs::create_dir_all(data.join("capture/run.lock")).unwrap();
        let env = Env::from_pairs([("HOME", "/nowhere")]);
        let host = Host {
            env: &env,
            vars: HashMap::new(),
            data: data.clone(),
            claude: None,
        };
        let transcript = temp.path().join("s.jsonl");
        let input = format!(
            r#"{{"transcript_path": {}}}"#,
            json_text(&transcript.to_string_lossy())
        );
        assert_eq!(hook(&host, input.as_bytes()), 0);
        let log = std::fs::read_to_string(data.join("capture/log.jsonl")).unwrap();
        assert!(log.contains("the sweep failed: "), "{log}");
    }

    /// `text` as a JSON string.
    fn json_text(text: &str) -> String {
        mem_core::py::json::value::PyValue::Str(text.to_owned())
            .dumps(mem_core::py::json::Mode::Utf8)
    }
}
