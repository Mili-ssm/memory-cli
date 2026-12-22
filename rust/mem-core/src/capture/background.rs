//! What the background capture decides (`capture/auto.py`, `capture/sweep.py`): its limits, when a window failed
//! and what that leaves saved, the line of the log, and which files a sweep may look at. Pure: the clock, the files
//! and the sessions stay with the caller.

use super::state::Session;
use crate::py::json::value::{PyValue, parse_value_state};
use std::path::{Path, PathBuf};

/// Windows read in one trigger.
pub const MAX_WINDOWS: u64 = 3;
/// New memories one trigger may write.
pub const MAX_NEW_PER_TRIGGER: u64 = 5;
/// Tries of one window before its offset moves on.
pub const MAX_ATTEMPTS: u64 = 2;
pub const LOCK_WAIT_SECONDS: f64 = 900.0;
pub const SWEEP_LOCK_WAIT_SECONDS: f64 = 30.0;
pub const PRE_COMPACT_DELAY_SECONDS: f64 = 300.0;
pub const LOCK_POLL_SECONDS: f64 = 5.0;
/// A floor, so a zero poll cannot spin until the deadline.
pub const MIN_LOCK_POLL_SECONDS: f64 = 0.01;
pub const KEEP_RUNS: usize = 20;
pub const KEEP_RUN_DAYS: u32 = 14;
/// A session changed this recently may still be open.
const SWEEP_IDLE_SECONDS: f64 = 6.0 * 3600.0;
pub const SWEEP_MAX_AGE_DAYS: u32 = 7;
/// Runs that start a model session at one start.
const SWEEP_MAX_SESSIONS: u64 = 2;
/// Candidate files one start may examine.
const SWEEP_MAX_EXAMINED: u64 = 10;
/// Sessions swept per UTC day for one data folder.
const SWEEP_MAX_PER_DAY: u64 = 4;
/// Lines of a transcript the sweep reads to find its working folder.
pub const CWD_SCAN_LINES: usize = 200;
/// A first line longer than this is not a Codex `session_meta`.
pub const FIRST_LINE_LIMIT: u64 = 1 << 20;
/// A Codex day folder sits at `sessions/YYYY/MM/DD`.
const DAY_DEPTH: usize = 3;
const DEFAULT_BUDGET: f64 = 0.25;

fn number(value: Option<&str>) -> Option<f64> {
    value?.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

/// A delay or a wait named by the environment, else `default`.
#[must_use]
pub fn seconds(value: Option<&str>, default: f64) -> f64 {
    number(value).filter(|n| *n >= 0.0).unwrap_or(default)
}

/// The budget of one window from the plugin option, else the default.
#[must_use]
pub fn session_budget(value: Option<&str>) -> f64 {
    number(value).filter(|n| *n > 0.0).unwrap_or(DEFAULT_BUDGET)
}

/// `reason` with every token that holds a `/` replaced, so a log line carries no path.
#[must_use]
pub fn without_paths(reason: &str) -> String {
    reason
        .split_whitespace()
        .map(|token| if token.contains('/') { "(path)" } else { token })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Why a window counts as failed: a failed run, or candidates that `mem` could not record at all. `rows` holds the
/// reason of each candidate applied.
#[must_use]
pub fn window_failure(
    code: i32,
    reason: Option<&str>,
    kept: usize,
    rows: &[Option<&str>],
) -> Option<String> {
    if code != 0 {
        let given = reason.filter(|r| !r.is_empty()).map(str::to_owned);
        return Some(given.unwrap_or_else(|| format!("exit code {code}")));
    }
    let unrecorded = |row: Option<&str>| {
        row.is_some_and(|r| r.starts_with("mem could not run") || r.starts_with("mem failed"))
    };
    (kept > 0 && !rows.is_empty() && rows.iter().all(|row| unrecorded(*row)))
        .then(|| rows[0].unwrap_or_default().to_owned())
}

/// What is saved after a failed window that ended at line `last`: a retry from the same offset, or, after
/// [`MAX_ATTEMPTS`], the window given up. The flag says it was given up.
#[must_use]
pub fn after_failure(saved: Session, last: u64) -> (Session, bool) {
    let attempts = saved.attempts.saturating_add(1);
    if attempts < MAX_ATTEMPTS {
        return (Session { attempts, ..saved }, false);
    }
    (
        Session {
            offset: last,
            attempts: 0,
        },
        true,
    )
}

/// The line one `auto` run adds to `log.jsonl`: counts only.
#[derive(Debug, Clone, Default)]
pub struct LogLine {
    pub t: String,
    pub trigger: String,
    pub session: String,
    pub windows: u64,
    pub modeled: bool,
    pub kept: u64,
    pub remembered: u64,
    pub sighting: u64,
    pub left_out: u64,
    pub cost: Option<f64>,
    pub offset: u64,
    pub more: bool,
    pub skipped: Option<String>,
    pub failed: Option<String>,
    pub given_up: u64,
    pub ms: u64,
}

fn dict(pairs: Vec<(&str, PyValue)>) -> PyValue {
    PyValue::Dict(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

impl LogLine {
    /// The line in Python's key order.
    #[must_use]
    pub fn value(&self) -> PyValue {
        let int = |n: u64| PyValue::Int(n.into());
        let text = |t: &Option<String>| t.clone().map_or(PyValue::Null, PyValue::Str);
        let written = dict(vec![
            ("remembered", int(self.remembered)),
            ("sighting", int(self.sighting)),
            ("skipped", int(self.left_out)),
        ]);
        dict(vec![
            ("t", PyValue::Str(self.t.clone())),
            ("trigger", PyValue::Str(self.trigger.clone())),
            ("session", PyValue::Str(self.session.clone())),
            ("windows", int(self.windows)),
            ("modeled", PyValue::Bool(self.modeled)),
            ("kept", int(self.kept)),
            ("written", written),
            ("cost", self.cost.map_or(PyValue::Null, PyValue::Float)),
            ("offset", int(self.offset)),
            ("more", PyValue::Bool(self.more)),
            ("skipped", text(&self.skipped)),
            ("failed", text(&self.failed)),
            ("given_up", int(self.given_up)),
            ("ms", int(self.ms)),
        ])
    }
}

/// Whether a file last changed `age` seconds ago is idle and not too old for a sweep.
#[must_use]
pub fn sweepable(age: f64) -> bool {
    (SWEEP_IDLE_SECONDS..=f64::from(SWEEP_MAX_AGE_DAYS) * 86_400.0).contains(&age)
}

/// Whether one start of a sweep has done enough: `used` model runs, `examined` files, `today` sessions this day.
#[must_use]
pub fn sweep_limit_reached(used: u64, examined: u64, today: u64) -> bool {
    used >= SWEEP_MAX_SESSIONS || examined >= SWEEP_MAX_EXAMINED || today >= SWEEP_MAX_PER_DAY
}

/// The `sessions` folder above the `YYYY/MM/DD` day folder of a Codex rollout.
#[must_use]
pub fn codex_root(transcript: &Path) -> Option<PathBuf> {
    let mut above = transcript.ancestors().skip(1);
    for _ in 0..DAY_DEPTH {
        let name = above.next()?.file_name()?.to_str()?;
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    above.next().map(Path::to_path_buf)
}

/// The `cwd` of one transcript line, if it has one.
#[must_use]
pub fn cwd_value(line: &[u8]) -> Option<String> {
    if !line.windows(5).any(|part| part == b"\"cwd\"") {
        return None;
    }
    let item = parse_value_state(std::str::from_utf8(line).ok()?)
        .ok()
        .flatten()?;
    if !matches!(item, PyValue::Dict(_)) {
        return None;
    }
    // a Codex rollout keeps it in `session_meta` and `turn_context`
    let nested = item.get("payload").and_then(|payload| match payload {
        PyValue::Dict(_) => payload.get("cwd"),
        _ => None,
    });
    let value = item.get("cwd").filter(|v| v.truthy()).or(nested)?;
    match value {
        PyValue::Str(text) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// The `session_meta` payload of the first line of a Codex rollout; `None` when the line is not one.
#[must_use]
pub fn rollout_meta(first_line: &str) -> Option<PyValue> {
    if !super::codex::is_rollout(first_line) {
        return None;
    }
    let entry = parse_value_state(first_line).ok().flatten()?;
    entry
        .get("payload")
        .filter(|payload| matches!(payload, PyValue::Dict(_)))
        .cloned()
}

/// Whether a rollout belongs to the owner's own thread; a missing key is one, as the decoder reads it.
#[must_use]
pub fn owner_thread(meta: &PyValue) -> bool {
    meta.get("thread_source")
        .is_none_or(|source| *source == PyValue::Str("user".to_owned()))
}

#[cfg(test)]
mod tests;
