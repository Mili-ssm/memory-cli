//! The failure lines of the background runs and the settled line (`core/auto_state.py`, `core/jobs.py`,
//! `settle/state.py`, `capture/state.py`, `hooks._corroborate_failure_line`).
//!
//! Python keeps going with a line missing when building one raises (`_session_notice`): that is `Ok(None)` here.
//! Values whose Python `str()` this port does not reproduce (floats, lists, a text where a number is read) are
//! [`Unsupported`].

use super::Unsupported;
use crate::files::is_file;
use crate::files::{resolve, store_hash};
use crate::platform::state_file::{self, StateFile};
use crate::py::json::value::parse_value_state;
use crate::py::{squash, universal_newlines};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const STATUS_NAME: &str = "status.json";
const STALE_RUNNING_SECONDS: f64 = 3600.0;
pub(super) const REASON_CAP: usize = 200;
const SETTLE_LOG: &str = ".settle-log";
const SETTLE_STATE: &str = ".settle-state.json";
/// The settlings that changed a record, in the order the line lists them.
const SETTLE_WORDS: [(&str, &str); 2] = [("merge", "merged"), ("supersede", "superseded")];
/// Past this many seconds the local day may fall in year 10000, where Python raises.
const LATEST_SECONDS: f64 = 253_402_214_400.0;

/// `json.loads` of a text: `None` when Python would also fail. Python reads `NaN`, `Infinity` and numbers past
/// the float range, which serde does not.
///
/// Not `py::json::parse`: that one also defers a lone surrogate escape and nesting past 128, which here read as not
/// JSON. Merging them would widen what this command defers to Python.
pub(super) fn parse(text: &str) -> Result<Option<Value>, Unsupported> {
    match serde_json::from_str::<Value>(text) {
        Ok(value) => Ok(Some(value)),
        Err(error) => {
            if text.contains("NaN")
                || text.contains("Infinity")
                || error.to_string().starts_with("number out of range")
            {
                Err(Unsupported::new(
                    "a JSON number Python reads and this port does not",
                ))
            } else {
                Ok(None)
            }
        }
    }
}

/// `Path.read_text(encoding="utf-8")` with universal newlines; `None` when it raises.
pub(super) fn read_text(path: &Path) -> Option<String> {
    let text = String::from_utf8(std::fs::read(path).ok()?).ok()?;
    Some(universal_newlines(&text))
}

/// `jobs.read_json`: the file's object, `{}` for anything else.
pub(super) fn read_object(path: &Path) -> Result<Map<String, Value>, Unsupported> {
    let Some(text) = read_text(path) else {
        return Ok(Map::new());
    };
    Ok(match parse(&text)? {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    })
}

/// Python truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `isinstance(value, int)` (a boolean is one): `None` for anything else.
///
/// # Errors
/// [`Unsupported`] for an integer past 64 bits.
pub(super) fn int_of(value: Option<&Value>) -> Result<Option<i64>, Unsupported> {
    match value {
        Some(Value::Bool(b)) => Ok(Some(i64::from(*b))),
        Some(Value::Number(n)) if n.is_i64() => Ok(n.as_i64()),
        Some(Value::Number(n)) if n.is_u64() => Err(Unsupported::new("an integer past 64 bits")),
        _ => Ok(None),
    }
}

/// `str(value)` for the values this port reproduces.
fn text_of(value: &Value) -> Result<String, Unsupported> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Null => Ok("None".to_owned()),
        Value::Bool(b) => Ok(if *b { "True" } else { "False" }.to_owned()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        _ => Err(Unsupported::new(
            "a value whose Python text this port does not reproduce",
        )),
    }
}

/// `" ".join(text.split())[:200]`.
fn reason_of(value: &Value) -> Result<String, Unsupported> {
    let text = text_of(value)?;
    Ok(squash(&text).chars().take(REASON_CAP).collect())
}

fn log_of(value: &Value) -> Result<String, Unsupported> {
    if truthy(value) {
        text_of(value)
    } else {
        Ok("(none)".to_owned())
    }
}

/// `{at, reason, log}` of `jobs.failure`.
struct Failure {
    at: Value,
    reason: Value,
    log: Value,
}

/// `jobs.failure`: the unacknowledged failure of the last runs.
fn failure(status: &Map<String, Value>, now: f64) -> Option<Failure> {
    if let Some(Value::Object(found)) = status.get("failure")
        && let Some(reason) = found.get("reason").filter(|r| truthy(r))
    {
        return Some(Failure {
            at: found.get("at").cloned().unwrap_or(Value::Null),
            reason: reason.clone(),
            log: found.get("log").cloned().unwrap_or(Value::Null),
        });
    }
    let started = status.get("started")?;
    let seconds = match started {
        Value::Number(n) => n.as_f64()?,
        Value::Bool(b) => f64::from(u8::from(*b)),
        _ => return None,
    };
    (status.get("state") == Some(&Value::String("running".to_owned()))
        && now - seconds > STALE_RUNNING_SECONDS)
        .then(|| Failure {
            at: started.clone(),
            reason: Value::String("the run did not finish".to_owned()),
            log: status
                .get("log")
                .cloned()
                .unwrap_or_else(|| Value::String(String::new())),
        })
}

/// The local day of a timestamp, as `datetime.fromtimestamp(seconds).date().isoformat()`; `None` where Python raises.
fn local_day(seconds: f64) -> Result<Option<String>, Unsupported> {
    if !(0.0..=LATEST_SECONDS).contains(&seconds) {
        return Err(Unsupported::new(
            "a timestamp whose local day depends on the platform",
        ));
    }
    let whole = seconds.trunc();
    let micros = ((seconds - whole) * 1e6).round_ties_even();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "bounded to 0..=LATEST_SECONDS above"
    )]
    let second = whole as i64 + i64::from(micros >= 1e6);
    let Ok(stamp) = jiff::Timestamp::from_second(second) else {
        return Ok(None);
    };
    let day = stamp.to_zoned(jiff::tz::TimeZone::system()).date();
    Ok(Some(day.strftime("%Y-%m-%d").to_string()))
}

/// `float(at or now)` read as a timestamp: `Ok(None)` where Python raises.
fn day_of(at: &Value, now: f64) -> Result<Option<String>, Unsupported> {
    if !truthy(at) {
        return local_day(now);
    }
    match at {
        Value::Number(n) => n.as_f64().map_or(Ok(None), local_day),
        Value::Bool(_) => local_day(1.0),
        Value::String(_) => Err(Unsupported::new("a text where a timestamp is read")),
        _ => Ok(None),
    }
}

/// `jobs.failure_line`: the line `mem session-index` adds after a failed run of the job whose status is in `folder`.
fn job_line(
    folder: &Path,
    (kind, ack): (&str, &str),
    now: f64,
) -> Result<Option<String>, Unsupported> {
    let Some(found) = failure(&read_object(&folder.join(STATUS_NAME))?, now) else {
        return Ok(None);
    };
    let Some(when) = day_of(&found.at, now)? else {
        return Ok(None);
    };
    let (reason, log) = (reason_of(&found.reason)?, log_of(&found.log)?);
    Ok(Some(format!(
        "Automatic {kind} failed on {when}: {reason}; log: {log} ({ack} ack clears this)."
    )))
}

/// The state folder of one store's job: `<data>/<job>/<first 12 of sha1(resolved store)>`.
///
/// # Errors
/// [`Unsupported`] for a store path that is not UTF-8.
pub fn store_dir(data: &Path, job: &str, store: &Path) -> Result<PathBuf, Unsupported> {
    let resolved = resolve(store);
    let text = resolved
        .to_str()
        .ok_or_else(|| Unsupported::new("a store path that is not UTF-8"))?;
    Ok(data.join(job).join(store_hash(text)))
}

/// `auto_state.failure_line`.
pub(super) fn auto_line(
    data: Option<&Path>,
    store: Option<&Path>,
    now: f64,
) -> Result<Option<String>, Unsupported> {
    let (Some(data), Some(store)) = (data, store) else {
        return Ok(None);
    };
    job_line(
        &store_dir(data, "auto", store)?,
        ("curation", "mem-auto"),
        now,
    )
}

/// `settle.state.failure_line`.
pub(super) fn settle_line(
    data: Option<&Path>,
    store: Option<&Path>,
    now: f64,
) -> Result<Option<String>, Unsupported> {
    let (Some(data), Some(store)) = (data, store) else {
        return Ok(None);
    };
    job_line(
        &store_dir(data, "settle", store)?,
        ("settling", "mem-settle"),
        now,
    )
}

/// `capture.state.failure_line`: a date it cannot read falls back to today.
pub(super) fn capture_line(data: Option<&Path>, now: f64) -> Result<Option<String>, Unsupported> {
    let Some(data) = data else {
        return Ok(None);
    };
    let path = data.join("capture").join(STATUS_NAME);
    if let StateFile::Unusable(why) = state_file::read(&path, parse_value_state) {
        let refusal = state_file::refusal(path.display(), &why);
        return Ok(Some(format!("Automatic capture is stopped: {refusal}.")));
    }
    let status = read_object(&path)?;
    let Some(found) = failure(&status, now) else {
        return Ok(None);
    };
    let when = match day_of(&found.at, now)? {
        Some(day) => day,
        None => match local_day(now)? {
            Some(day) => day,
            None => return Ok(None),
        },
    };
    let (reason, log) = (reason_of(&found.reason)?, log_of(&found.log)?);
    Ok(Some(format!(
        "Automatic capture failed on {when}: {reason}; log: {log} (mem-capture ack clears this)."
    )))
}

/// `hooks._corroborate_failure_line`.
pub(super) fn corroborate_line(
    data: Option<&Path>,
    now: f64,
) -> Result<Option<String>, Unsupported> {
    let Some(data) = data else {
        return Ok(None);
    };
    let status = read_object(&data.join("corroborate").join(STATUS_NAME))?;
    let Some(found) = failure(&status, now) else {
        return Ok(None);
    };
    let reason = reason_of(&found.reason)?;
    Ok(Some(format!(
        "memory: the last corroboration pass failed ({reason}): see mem-corroborate status, then mem-corroborate ack."
    )))
}

/// `settle_verdicts.read_log`: the objects among the lines of the log.
fn read_log(folder: &Path) -> Result<Option<Vec<Map<String, Value>>>, Unsupported> {
    let Ok(bytes) = std::fs::read(folder.join(SETTLE_LOG)) else {
        return Ok(Some(Vec::new())); // an OSError is an empty log
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(None); // a UnicodeDecodeError is not caught: the line is left out
    };
    let text = universal_newlines(&text);
    let mut found = Vec::new();
    for line in text.split('\n') {
        if let Some(Value::Object(entry)) = parse(line)? {
            found.push(entry);
        }
    }
    Ok(Some(found))
}

/// `settle.state.settled_line`: one line while settlings that changed a record, not acknowledged and not undone,
/// exist.
pub(super) fn settled_line(folder: Option<&Path>) -> Result<Option<String>, Unsupported> {
    let Some(folder) = folder else {
        return Ok(None);
    };
    if !is_file(&folder.join(SETTLE_LOG)) {
        return Ok(None);
    }
    let acked = int_of(read_object(&folder.join(SETTLE_STATE))?.get("acked"))?.unwrap_or(0);
    let Some(log) = read_log(folder)? else {
        return Ok(None);
    };
    let mut undone: HashMap<i64, Value> = HashMap::new();
    for entry in &log {
        if let Some(target) = int_of(entry.get("undo"))? {
            undone.insert(target, entry.get("date").cloned().unwrap_or(Value::Null));
        }
    }
    let mut counts = [0usize; 2];
    let mut dates: Vec<String> = Vec::new();
    for entry in &log {
        let Some(seq) = int_of(entry.get("seq"))? else {
            continue;
        };
        if seq <= acked || undone.get(&seq).is_some_and(truthy) {
            continue;
        }
        match entry.get("decision") {
            Some(Value::Array(_) | Value::Object(_)) => return Ok(None), // unhashable: Python raises
            Some(Value::String(decision)) => {
                let Some(slot) = SETTLE_WORDS.iter().position(|(d, _)| d == decision) else {
                    continue;
                };
                counts[slot] += 1;
                let Some(date) = entry.get("date") else {
                    return Ok(None); // KeyError
                };
                dates.push(text_of(date)?);
            }
            _ => {}
        }
    }
    let Some(since) = dates.into_iter().min() else {
        return Ok(None);
    };
    let parts: Vec<String> = SETTLE_WORDS
        .iter()
        .zip(counts)
        .filter(|(_, n)| *n > 0)
        .map(|((_, word), n)| format!("{n} {word}"))
        .collect();
    Ok(Some(format!(
        "memory: settled since {since}: {}; see mem settle log (undo: mem settle undo <n>; hide: mem settle ack).",
        parts.join(", ")
    )))
}

#[cfg(test)]
mod tests;
