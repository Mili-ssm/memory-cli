//! `mem settle log`, `due`, `pending` and `undo` (`commands/memory/settle.py`, `settle/verdicts.py`): the folder, the
//! read-only refusal and the dispatch they share.
//!
//! `log` and `due` read the settle state when `.settle-state.json` already exists and is a valid state: Python
//! writes the state on first use (and may append to `.gitignore`), and words a state it cannot read itself, both
//! [`Outcome::Defer`], decided before anything is touched. So are the log lines and values whose Python text this
//! port does not reproduce. Neither takes a lock or writes a usage line. `pending` is in [`pending`], `undo` in [`undo`].

mod apply;
mod found;
mod lock;
mod pending;
mod state;
mod undo;

use crate::config::Env;
use crate::files::is_dir;
use crate::memories::search::Folders;
use crate::memories::{
    self, Memory, Outcome, READ_ONLY_MEMORIES, Scope, Unsupported, defer, done, in_read_only_store,
    load_memories,
};
use crate::py::{json::parse, universal_newlines};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

pub(super) const STATE_NAME: &str = ".settle-state.json";
pub(super) const LOG_NAME: &str = ".settle-log";
const NOT_REPRODUCED: &str = "a settle state or log this port does not read as Python does";

/// The subcommand asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Subcommand<'a> {
    /// `settle log [--all]`.
    Log { all: bool },
    /// `settle due --minutes M`.
    Due { minutes: f64 },
    /// `settle pending [--json]`.
    Pending { json: bool },
    /// `settle undo N`.
    Undo { number: i64 },
    /// `settle apply --verdicts F`.
    Apply { verdicts: &'a str },
}

/// What a settle subcommand is asked from.
pub struct Request<'a> {
    pub env: &'a Env,
    /// The store named by `--root` or the environment, when it is a folder.
    pub store: Option<&'a Path>,
    /// Today as `YYYY-MM-DD`.
    pub today: &'a str,
    /// `time.time()`.
    pub now: f64,
    pub subcommand: Subcommand<'a>,
}

/// Runs the subcommand. A deferral leaves no trace (see [`pending`] for the one exception).
#[must_use]
pub fn settle(request: &Request) -> Outcome {
    match answer(request) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn answer(request: &Request) -> Result<Outcome, Outcome> {
    let unsupported = |_| Outcome::Defer(NOT_REPRODUCED.to_owned());
    let folders = Folders::new(request.env).map_err(unsupported)?;
    let folder = folders.memories_root(request.store).map_err(unsupported)?;
    let Some(folder) = folder.filter(|folder| is_dir(folder)) else {
        // `_settle_missing_folder`: `log` and `pending` are silent, `due` has nothing due
        return Ok(match request.subcommand {
            Subcommand::Due { .. } => done(String::new(), String::new(), 1),
            Subcommand::Undo { .. } | Subcommand::Apply { .. } => done(
                String::new(),
                "mem: there is no global memories folder.\n".to_owned(),
                2,
            ),
            _ => done(String::new(), String::new(), 0),
        });
    };
    if in_read_only_store(request.store, &[&folder]) {
        return Ok(done(String::new(), format!("{READ_ONLY_MEMORIES}\n"), 2));
    }
    let out = match request.subcommand {
        Subcommand::Pending { json } => return pending::run(&folder, request, json),
        Subcommand::Undo { number } => return undo::run(&folder, request, number),
        Subcommand::Apply { verdicts } => return apply::run(&folder, request, verdicts),
        Subcommand::Log { all } => {
            let state = load_state(&folder)?;
            let log = read_log(&folder)?;
            let lines = listing(&state, &log, all).map_err(unsupported)?;
            if lines.is_empty() {
                String::new()
            } else {
                lines.join("\n") + "\n"
            }
        }
        Subcommand::Due { minutes } => {
            let state = load_state(&folder)?;
            match due(&folder, &state, minutes, request).map_err(unsupported)? {
                Some(count) => format!("{count}\n"),
                None => return Ok(done(String::new(), String::new(), 1)),
            }
        }
    };
    Ok(done(out, String::new(), 0))
}

/// `load_state` of an existing file: its object, when it holds a list of judged stems. Anything else is Python's.
fn load_state(folder: &Path) -> Result<Map<String, Value>, Outcome> {
    let read = std::fs::read(folder.join(STATE_NAME))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok());
    let Some(text) = read else {
        return defer("no settle state to read: Python writes it on first use");
    };
    match parse(&universal_newlines(&text)) {
        Ok(Some(Value::Object(state))) if matches!(state.get("judged"), Some(Value::Array(_))) => {
            Ok(state)
        }
        _ => defer("a settle state Python words itself"),
    }
}

/// `settle_verdicts.read_log`: the objects among the lines. A log that is not UTF-8 or holds a line only Python
/// reads is Python's; one that cannot be read is empty.
fn read_log(folder: &Path) -> Result<Vec<Map<String, Value>>, Outcome> {
    Ok(read_log_lines(folder)?
        .into_iter()
        .map(|(_, entry)| entry)
        .collect())
}

/// A line of the log and the object it holds.
type LogLine = (String, Map<String, Value>);

/// [`read_log`] with the text of each line, for a reader that needs the order of an object's keys.
fn read_log_lines(folder: &Path) -> Result<Vec<LogLine>, Outcome> {
    let Ok(bytes) = std::fs::read(folder.join(LOG_NAME)) else {
        return Ok(Vec::new());
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return defer(NOT_REPRODUCED);
    };
    let mut found = Vec::new();
    for line in universal_newlines(&text).split('\n') {
        match parse(line) {
            Ok(Some(Value::Object(entry))) => found.push((line.to_owned(), entry)),
            Ok(_) => {}
            Err(_) => return defer(NOT_REPRODUCED),
        }
    }
    Ok(found)
}

/// The lower-case hex of the SHA-256 of `bytes` (`hashlib.sha256(...).hexdigest()`).
pub(super) fn sha_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

fn odd() -> Unsupported {
    Unsupported::new("a settle value whose Python text this port does not reproduce")
}

/// `isinstance(value, int)`, a boolean included.
fn integer(value: Option<&Value>) -> Result<Option<i64>, Unsupported> {
    match value {
        Some(Value::Bool(b)) => Ok(Some(i64::from(*b))),
        Some(Value::Number(n)) if n.is_i64() => Ok(n.as_i64()),
        Some(Value::Number(n)) if n.is_u64() => Err(odd()),
        _ => Ok(None),
    }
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

/// `str(value)` of the values whose text this port reproduces.
fn shown(value: &Value) -> Result<String, Unsupported> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Null => Ok("None".to_owned()),
        Value::Bool(b) => Ok(if *b { "True" } else { "False" }.to_owned()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        _ => Err(odd()),
    }
}

/// `verdicts.listing`: one line per settling, the undone and acknowledged ones left out unless `everything`.
/// Python raises on a value of another type where this reads one (`KeyError`, `TypeError`, `AttributeError`):
/// that is [`Unsupported`], and the caller hands the call over.
fn listing(
    state: &Map<String, Value>,
    log: &[Map<String, Value>],
    everything: bool,
) -> Result<Vec<String>, Unsupported> {
    // Python compares with `acked` only when not listing everything
    let acked = match state.get("acked") {
        Some(value) if !everything => integer(Some(value))?.ok_or_else(odd)?,
        _ => 0,
    };
    let mut undone: HashMap<i64, Value> = HashMap::new();
    for entry in log {
        if let Some(target) = integer(entry.get("undo"))? {
            undone.insert(target, entry.get("date").cloned().unwrap_or(Value::Null));
        }
    }
    let mut out = Vec::new();
    for entry in log {
        let Some(seq) = integer(entry.get("seq"))? else {
            continue;
        };
        if matches!(entry.get("seq"), Some(Value::Bool(_))) {
            return Err(odd()); // `True` prints as text
        }
        let undone = undone.get(&seq).filter(|date| truthy(date));
        if !everything && (seq <= acked || undone.is_some()) {
            continue;
        }
        let text = |key: &str| entry.get(key).ok_or_else(odd).and_then(shown);
        let claim = |key: &str| match entry.get("claims") {
            None => Ok(String::new()),
            Some(Value::Object(claims)) => claims.get(key).map_or(Ok(String::new()), shown),
            Some(_) => Err(odd()),
        };
        let mark = match undone {
            Some(date) => format!("  (undone {})", shown(date)?),
            None => String::new(),
        };
        out.push(format!(
            "{seq}\t{}\t{}\t{} | {}{mark}",
            text("date")?,
            text("decision")?,
            claim("older")?,
            claim("newer")?,
        ));
    }
    Ok(out)
}

/// `verdicts.due`: the number of new memories, `None` when the last apply is recent or nothing is new.
fn due(
    folder: &Path,
    state: &Map<String, Value>,
    minutes: f64,
    request: &Request,
) -> Result<Option<usize>, Unsupported> {
    let last = match state.get("last_apply") {
        Some(Value::Bool(b)) => Some(f64::from(u8::from(*b))),
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    };
    if last.is_some_and(|last| request.now - last <= minutes * 60.0) {
        return Ok(None);
    }
    let judged = judged(state)?;
    let count = load_memories(folder, Scope::Global)
        .iter()
        .filter(|memory| counts_as_new(memory, &judged, request.today))
        .count();
    Ok((count > 0).then_some(count))
}

fn counts_as_new(memory: &Memory, judged: &HashSet<&str>, today: &str) -> bool {
    !judged.contains(memory.handle.as_str())
        && memory.is_live(today)
        && !matches!(memory.origin, Some("pipeline" | "web"))
        && !memories::quarantined(memory)
}

/// `set(state["judged"])`: the stems, when all are text (Python raises on a list element).
fn judged(state: &Map<String, Value>) -> Result<HashSet<&str>, Unsupported> {
    let Some(Value::Array(list)) = state.get("judged") else {
        return Err(odd());
    };
    list.iter()
        .map(|stem| stem.as_str().ok_or_else(odd))
        .collect()
}

#[cfg(test)]
mod tests;
