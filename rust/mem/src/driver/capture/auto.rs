//! `mem-capture auto` (`capture/auto.py`): the hook's input, the lock, the windows of one session from its saved
//! offset, the status and log files and the detached corroboration.

use super::cli::Args;
use super::window::{self, End, Ran};
use super::{Host, NAME};
use crate::driver::jobs::{self, RunLock};
use crate::driver::start;
use crate::driver::{Step, os, start_entry};
use mem_core::capture::background::{self as rules, LogLine};
use mem_core::capture::context::{self, Project};
use mem_core::capture::state::{self, Session};
use mem_core::config::{Env, expand_user, local_time};
use mem_core::platform::{files, interrupt};
use mem_core::py::PyError;
use mem_core::py::json::value::{PyValue, parse_value_state};
use std::fs::File;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const BUDGET_OPTION: &str = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE_BUDGET";
const MODEL: &str = "haiku";

/// One `auto` run of a transcript.
pub(super) struct Request<'a> {
    pub trigger: &'a str,
    pub transcript: &'a Path,
    pub project: Project,
    pub lock_wait: f64,
}

/// Why a run ends early: a signal, or what Python would have raised.
enum Halt {
    Stopped(i32),
    Crash(PyError),
}

impl From<PyError> for Halt {
    fn from(error: PyError) -> Self {
        Self::Crash(error)
    }
}

/// The signal that ends a sweep or a run.
pub(super) struct Stopped(pub i32);

fn stopped() -> Result<(), Stopped> {
    interrupt::requested().map_or(Ok(()), |signal| Err(Stopped(signal)))
}

/// A sleep a signal cuts short.
fn pause(seconds: f64) -> Result<(), Stopped> {
    let started = Instant::now();
    let whole = Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX);
    while let Some(left) = whole
        .checked_sub(started.elapsed())
        .filter(|l| !l.is_zero())
    {
        stopped()?;
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
    stopped()
}

/// The capture lock, polled for up to `wait` seconds (`MEM_CAPTURE_LOCK_WAIT` overrides it); `None` while another
/// holder keeps it.
///
/// # Errors
/// The lock file cannot be made, or a signal ends the wait (`KeyboardInterrupt`).
pub(super) fn take_lock(env: &Env, folder: &Path, wait: f64) -> Step<Option<RunLock>> {
    let wait = rules::seconds(env.get("MEM_CAPTURE_LOCK_WAIT"), wait);
    let poll = rules::seconds(env.get("MEM_CAPTURE_LOCK_POLL"), rules::LOCK_POLL_SECONDS)
        .max(rules::MIN_LOCK_POLL_SECONDS);
    let deadline = jobs::now() + wait;
    loop {
        let lock = jobs::take_lock(folder)?;
        let left = deadline - jobs::now();
        if lock.is_some() || left <= 0.0 {
            return Ok(lock);
        }
        pause(poll.min(left)).map_err(|_| PyError::new("KeyboardInterrupt", ""))?;
    }
}

/// (transcript, cwd) of the hook JSON, `None` when either is missing or unusable.
fn hook_input(input: &[u8], env: &Env) -> Option<(PathBuf, PathBuf)> {
    let data = parse_value_state(std::str::from_utf8(input).ok()?)
        .ok()
        .flatten()?;
    let transcript = usable_path(&data, "transcript_path", env)?;
    let cwd = usable_path(&data, "cwd", env)?;
    (transcript.is_file() && cwd.is_dir()).then_some((transcript, cwd))
}

/// The local path the hook JSON holds under `key`, `~` expanded.
pub(super) fn usable_path(data: &PyValue, key: &str, env: &Env) -> Option<PathBuf> {
    match data.get(key) {
        Some(PyValue::Str(text)) if !text.is_empty() && !files::is_remote_or_device_path(text) => {
            expand_user(text, env).ok()
        }
        _ => None,
    }
}

/// One log line for a hook run without usable input, so the run is not invisible.
pub(super) fn log_unusable(data: &Path, trigger: &str, reason: &str) {
    let text = |t: &str| PyValue::Str(t.to_owned());
    let line = PyValue::Dict(vec![
        ("t".to_owned(), PyValue::Str(state::utc_stamp(jobs::now()))),
        ("trigger".to_owned(), text(trigger)),
        ("skipped".to_owned(), text(reason)),
    ]);
    let _ = jobs::append_json_line(&state::capture_dir(data), &line);
}

/// The project of a session that worked in `cwd`, with everything a window will read of it.
///
/// # Errors
/// Why this port cannot read it.
pub(super) fn project_of(host: &Host, cwd: &Path) -> Result<Project, String> {
    let today = local_time(jobs::now(), "%Y-%m-%d").ok_or("a clock out of range")?;
    let found = context::capture_project(host.env, cwd, &today).map_err(|why| why.0)?;
    if let Project::Ready(project) = &found {
        let mut vars = host.vars.clone();
        let name = project.to_str().ok_or("a project path that is not UTF-8")?;
        vars.insert("MEM_PROJECT".to_owned(), name.to_owned());
        let env = Env::from_pairs(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        context::gather(&env, project, &today).map_err(|why| why.0)?;
    }
    Ok(found)
}

/// `auto` from a hook: the exit code, or `None` when Python must answer (nothing is written).
pub(super) fn hook(host: &Host, trigger: &str, input: &[u8]) -> Option<i32> {
    let Some((transcript, cwd)) = hook_input(input, host.env) else {
        let reason = "hook input: no JSON with a readable transcript_path and cwd";
        log_unusable(&host.data, trigger, reason);
        return Some(0);
    };
    let request = Request {
        trigger,
        transcript: &transcript,
        project: project_of(host, &cwd).ok()?,
        lock_wait: rules::LOCK_WAIT_SECONDS,
    };
    interrupt::install();
    Some(match run(host, &request) {
        Ok(_) => 0,
        Err(Stopped(signal)) => interrupt::exit_code(signal),
    })
}

struct Job<'a> {
    host: &'a Host<'a>,
    request: &'a Request<'a>,
    cdir: PathBuf,
    session: String,
    start: Instant,
    line: LogLine,
    logged: bool,
    lock: Option<RunLock>,
    saved: Session,
    new: u64,
    modeled: u64,
}

/// The whole of `auto` for one transcript; the run's log line.
///
/// # Errors
/// [`Stopped`]: a signal ended it; only what was already saved is kept.
pub(super) fn run(host: &Host, request: &Request) -> Result<LogLine, Stopped> {
    let session = request
        .transcript
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut job = Job {
        host,
        request,
        cdir: state::capture_dir(&host.data),
        line: LogLine {
            t: state::utc_stamp(jobs::now()),
            trigger: request.trigger.to_owned(),
            session: session.clone(),
            ..LogLine::default()
        },
        session,
        start: Instant::now(),
        logged: false,
        lock: None,
        saved: Session::default(),
        new: 0,
        modeled: 0,
    };
    let corroborate = match job.attempt() {
        Ok(corroborate) => corroborate,
        Err(Halt::Stopped(signal)) => return Err(Stopped(signal)),
        Err(Halt::Crash(error)) => {
            stopped()?;
            job.report_crash(&error);
            false
        }
    };
    let line = job.line;
    drop(job.lock);
    if corroborate {
        let mut args = vec!["auto"];
        if let Some(claude) = &host.claude {
            args.extend(["--claude", claude]);
        }
        start_entry("mem-corroborate", &args, host.vars.clone());
    }
    Ok(line)
}

impl Job<'_> {
    fn finish_log(&mut self) -> Step<()> {
        self.line.ms = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        jobs::append_json_line(&self.cdir, &self.line.value())?;
        self.logged = true;
        Ok(())
    }

    fn skip(&mut self, why: &str) -> Result<bool, Halt> {
        self.line.skipped = Some(why.to_owned());
        self.finish_log()?;
        Ok(false)
    }

    /// Everything up to the end of the run; whether the corroboration pass should start.
    fn attempt(&mut self) -> Result<bool, Halt> {
        let project = match &self.request.project {
            Project::Ready(project) => project.clone(),
            Project::Unreachable => {
                return self.skip("the project's linked memory folder cannot be reached");
            }
            Project::NoMemoryFolder => return self.skip("the project has no memory folder"),
        };
        let env = self.host.env;
        if self.request.trigger == "pre-compact" {
            let delay = env.get("MEM_CAPTURE_DELAY");
            pause(rules::seconds(delay, rules::PRE_COMPACT_DELAY_SECONDS))
                .map_err(|stop| Halt::Stopped(stop.0))?;
        }
        let lock = take_lock(env, &self.cdir, self.request.lock_wait);
        if let Some(signal) = interrupt::requested() {
            return Err(Halt::Stopped(signal));
        }
        self.lock = lock?;
        if self.lock.is_none() {
            return self.skip("another capture is running");
        }
        // fails closed: a registry that cannot be read ends the run
        let excluded = state::is_excluded(&self.host.data, self.request.transcript)
            .map_err(|_| PyError::new("ExclusionRegistryError", ""))?;
        if excluded {
            return self.skip("transcript excluded");
        }
        if jobs::read_status(&self.cdir).is_err() {
            return self.skip("status.json cannot be read: delete it from the capture folder");
        }
        self.capture(&project)
    }

    /// The windows, then the end status and the log line.
    fn capture(&mut self, project: &Path) -> Result<bool, Halt> {
        let stamp = local_time(jobs::now(), "%Y%m%d-%H%M%S").unwrap_or_default();
        let run = self
            .cdir
            .join("runs")
            .join(format!("{stamp}-{}", std::process::id()));
        files::private_dir(&run).map_err(os(&run))?;
        let log = PyValue::Str(run.to_string_lossy().into_owned());
        jobs::save_status(
            &self.cdir,
            vec![
                ("state", PyValue::Str("running".to_owned())),
                ("started", PyValue::Float(jobs::now())),
                ("log", log.clone()),
            ],
            false,
        )?;
        self.read_windows(project, &run)?;
        let failed = self.line.failed.take();
        self.line.offset = self.saved.offset;
        self.line.failed = failed.as_deref().map(rules::without_paths);
        self.save_end(failed.as_deref(), log)?;
        self.finish_log()?;
        state::prune_runs(
            &self.cdir.join("runs"),
            rules::KEEP_RUNS,
            rules::KEEP_RUN_DAYS,
            jobs::now(),
        );
        Ok(failed.is_none() && self.line.remembered + self.line.sighting > 0)
    }

    fn save_end(&self, failed: Option<&str>, log: PyValue) -> Step<()> {
        let done = jobs::now();
        let state = if failed.is_some() { "failed" } else { "ok" };
        let mut changes = vec![
            ("state", PyValue::Str(state.to_owned())),
            ("finished", PyValue::Float(done)),
            ("cost", self.line.cost.map_or(PyValue::Null, PyValue::Float)),
        ];
        if let Some(reason) = failed {
            let failure = vec![
                ("at".to_owned(), PyValue::Float(done)),
                ("reason".to_owned(), PyValue::Str(reason.to_owned())),
                ("log".to_owned(), log),
            ];
            changes.push(("failure", PyValue::Dict(failure)));
        } else if self.modeled > 0 {
            changes.push(("failure", PyValue::Null));
        }
        jobs::save_status(&self.cdir, changes, false).map(drop)
    }

    fn save_session(&self) -> Step<()> {
        state::save_session(&self.host.data, &self.session, self.saved, jobs::now())
    }

    /// Read the session from its saved offset, in up to `MAX_WINDOWS` windows. `line.failed` holds the raw reason.
    fn read_windows(&mut self, project: &Path, run: &Path) -> Result<(), Halt> {
        let budget = rules::session_budget(self.host.env.get(BUDGET_OPTION));
        self.saved = match state::read_session(&self.host.data, &self.session) {
            Ok(saved) => saved,
            // offset 0 would send the whole session to the model again
            Err(why) => {
                self.line.failed = Some(why);
                return Ok(());
            }
        };
        if count_lines(self.request.transcript)? < self.saved.offset {
            self.saved = Session::default();
        }
        for number in 1..=rules::MAX_WINDOWS {
            if self.new >= rules::MAX_NEW_PER_TRIGGER || !self.step(project, run, number, budget)? {
                break;
            }
        }
        Ok(())
    }

    fn window(&self, project: &Path, out: &Path, budget: f64) -> Result<Ran, Halt> {
        let text = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(|| PyError::new("UnicodeError", "a path that is no text"))
        };
        let args = Args {
            transcript: text(self.request.transcript)?,
            out: text(out)?,
            project: Some(text(project)?),
            since_line: usize::try_from(self.saved.offset).unwrap_or(usize::MAX),
            forward: true,
            model: MODEL.to_owned(),
            budget,
            claude: self.host.claude.clone(),
            runner: None,
            no_rules: false,
            write: true,
            keep_work: false,
            quiet: true,
            allow_out_in_repo: true,
        };
        match window::window(&args, self.host.env, self.host.vars.clone()) {
            Some(End::Ran(ran)) => Ok(ran),
            Some(End::Stopped(signal)) => Err(Halt::Stopped(signal)),
            None => Err(PyError::new("Unsupported", NAME).into()),
        }
    }

    /// Add one window's result to the log line and the count of new memories.
    fn tally(&mut self, ran: &Ran) {
        let line = &mut self.line;
        line.windows += 1;
        line.modeled |= ran.modeled;
        if let Some(cost) = ran.cost {
            line.cost = Some(line.cost.unwrap_or(0.0) + cost);
        }
        line.kept += ran.kept as u64;
        for (outcome, _) in &ran.rows {
            match *outcome {
                "remembered" => {
                    line.remembered += 1;
                    self.new += 1;
                }
                "sighting" => line.sighting += 1,
                _ => line.left_out += 1,
            }
        }
    }

    /// One window; whether another follows.
    fn step(&mut self, project: &Path, run: &Path, number: u64, budget: f64) -> Result<bool, Halt> {
        let ran = self.window(project, &run.join(format!("window-{number}.json")), budget)?;
        self.tally(&ran);
        if ran.reason.as_deref() == Some(start::NO_CLAUDE) {
            // nothing can run: a skip, not a failure; `more` keeps the file open for a sweep
            self.line.skipped = Some(start::NO_CLAUDE.to_owned());
            self.line.more = true;
            jobs::append_log(
                run,
                &format!("window {number}: skipped: {}", start::NO_CLAUDE),
            )?;
            return Ok(false);
        }
        let rows: Vec<Option<&str>> = ran.rows.iter().map(|(_, why)| why.as_deref()).collect();
        let reason = rules::window_failure(ran.code, ran.reason.as_deref(), ran.kept, &rows);
        let mut said = format!(
            "window {number}: lines {}-{}, kept {}, dropped {}, written {}, more {}",
            ran.first,
            ran.last,
            ran.kept,
            ran.dropped,
            ran.rows.len(),
            if ran.more { "True" } else { "False" },
        );
        if let Some(reason) = &reason {
            said = format!("{said}, failed: {reason}");
        }
        jobs::append_log(run, &said)?;
        let last = ran.last as u64;
        if let Some(reason) = reason {
            self.line.failed = Some(reason);
            self.line.more = true;
            let (saved, gave_up) = rules::after_failure(self.saved, last);
            self.saved = saved;
            self.save_session()?;
            self.line.given_up += u64::from(gave_up);
            return Ok(false);
        }
        self.line.more = ran.more;
        let short = ran.reason.as_deref() == Some("too short");
        if short && !ran.more {
            return Ok(false);
        }
        self.modeled += u64::from(!short);
        self.saved = Session {
            offset: last,
            attempts: 0,
        };
        self.save_session()?;
        Ok(ran.more)
    }

    fn report_crash(&mut self, error: &PyError) {
        let reason = error.name.to_string();
        self.line.failed = Some(reason.clone());
        let log = jobs::read_status(&self.cdir)
            .ok()
            .and_then(|status| status.into_iter().find(|(key, _)| key == "log"))
            .map_or_else(|| PyValue::Str(String::new()), |(_, log)| log);
        let done = jobs::now();
        let failure = vec![
            ("at".to_owned(), PyValue::Float(done)),
            ("reason".to_owned(), PyValue::Str(reason)),
            ("log".to_owned(), log),
        ];
        let _ = jobs::save_status(
            &self.cdir,
            vec![
                ("state", PyValue::Str("failed".to_owned())),
                ("finished", PyValue::Float(done)),
                ("failure", PyValue::Dict(failure)),
            ],
            false,
        );
        if !self.logged {
            let _ = self.finish_log();
        }
    }
}

/// The lines of a file, a last one without its newline included.
pub(super) fn count_lines(path: &Path) -> Step<u64> {
    let mut reader = BufReader::new(File::open(path).map_err(os(path))?);
    let (mut lines, mut buffer) = (0, Vec::new());
    loop {
        buffer.clear();
        if reader.read_until(b'\n', &mut buffer).map_err(os(path))? == 0 {
            return Ok(lines);
        }
        lines += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::{Host, Project, Request, run};
    use mem_core::capture::state::{capture_dir, session_path};
    use mem_core::config::Env;
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;

    /// One run over a transcript of one session, with `unusable` of the data folder broken. No session may start,
    /// and the file stays as it is.
    fn refused(
        unusable: impl Fn(&Path) -> std::path::PathBuf,
    ) -> mem_core::capture::background::LogLine {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let path = unusable(&data);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{").unwrap();
        let transcript = temp.path().join("s.jsonl");
        fs::write(&transcript, "{}\n").unwrap();
        let env = Env::from_pairs([("HOME", "/nowhere")]);
        let host = Host {
            env: &env,
            vars: HashMap::new(),
            data,
            claude: Some("no-claude".to_owned()),
        };
        let request = Request {
            trigger: "stop",
            transcript: &transcript,
            project: Project::Ready(temp.path().to_owned()),
            lock_wait: 0.0,
        };
        let Ok(line) = run(&host, &request) else {
            panic!("no signal was sent");
        };
        assert_eq!((line.windows, line.modeled), (0, false));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
        line
    }

    #[test]
    fn an_unusable_session_file_starts_no_session() {
        let line = refused(|data| session_path(data, "s"));
        let why = line.failed.expect("a failure");
        assert!(why.contains(".json cannot be read"), "{why}");
    }

    #[test]
    fn an_unusable_status_file_starts_no_session() {
        let line = refused(|data| capture_dir(data).join("status.json"));
        let why = line.skipped.expect("a skip");
        assert!(why.contains("status.json cannot be read"), "{why}");
    }
}
