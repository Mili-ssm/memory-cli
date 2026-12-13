//! `mem settle log`, `due`, `pending` and `undo` (`commands/memory/settle.py`, `settle/verdicts.py`): the folder, the
//! read-only refusal and the dispatch they share.
//!
//! `log` and `due` read the settle state, and write it on first use as Python does (after the settle lines of the
//! store's `.gitignore`, see [`first_use`]); a state that cannot be read is answered with Python's words where they
//! are fixed ([`state::bad_text`]). Neither takes a lock or writes a usage line. A deferral is decided before any
//! write: what stays handed over is named where it is decided, and it is either a Python traceback (a log or state
//! value of another type, [`Outcome::Defer`] of kind byte-exact: the behavior is a crash, exit code 1 and a
//! traceback whose paths differ) or a JSON text this port's reader does not hold (NaN, Infinity, a number or escape
//! out of range, deep nesting: unported). `pending` is in [`pending`], `undo` in [`undo`], `apply` in [`apply`].

mod apply;
mod first_use;
mod found;
mod lock;
mod pending;
mod state;
mod undo;

use crate::config::Env;
use crate::files::{decode_utf8, is_dir};
use crate::memories::search::Folders;
use crate::memories::{
    self, Memory, Outcome, READ_ONLY_MEMORIES, Scope, Unsupported, defer_unported, done,
    in_read_only_store, load_memories,
};
use crate::py::repr::repr_float;
use crate::py::{json::parse, universal_newlines};
use serde_json::{Map, Value, json};
use state::refusal;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub(super) const STATE_NAME: &str = ".settle-state.json";
pub(super) const LOG_NAME: &str = ".settle-log";
const TRACEBACK: &str = "a settle value of another type, where Python ends in a traceback";
const BEYOND: &str = "a settle value whose Python text or number this port does not hold";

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
    /// `MEM_SANDBOX=1` (`platform::sandbox::active`): the project scope is its own `.memory/` only.
    pub sandboxed: bool,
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
    let folders = Folders::new(request.env, request.sandboxed).map_err(|_| unreadable_folders())?;
    let folder = folders
        .memories_root(request.store)
        .map_err(|_| unreadable_folders())?;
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
    match request.subcommand {
        Subcommand::Pending { json } => pending::run(&folder, request, json),
        Subcommand::Undo { number } => undo::run(&folder, request, number),
        Subcommand::Apply { verdicts } => apply::run(&folder, request, verdicts),
        Subcommand::Log { .. } | Subcommand::Due { .. } => read(&folder, request),
    }
}

fn unreadable_folders() -> Outcome {
    Outcome::unported("a memories folder this port does not locate as Python does")
}

/// `log` and `due`: the state (written first when there is none), then the answer. Everything that hands the call
/// over is decided before the first write; an answer that is an error still comes after the first use, as in Python.
fn read(folder: &Path, request: &Request) -> Result<Outcome, Outcome> {
    let (state, init) = load_state(folder)?;
    let answer = match request.subcommand {
        Subcommand::Log { all } => read_log(folder).and_then(|log| {
            let lines = listing(&state, &log, all).map_err(deferred)?;
            Ok(Outcome::Done {
                stdout: if lines.is_empty() {
                    String::new()
                } else {
                    lines.join("\n") + "\n"
                },
                stderr: String::new(),
                code: 0,
            })
        }),
        Subcommand::Due { minutes } => {
            match due(folder, &state, minutes, request).map_err(deferred)? {
                Some(count) => Ok(done(format!("{count}\n"), String::new(), 0)),
                None => Ok(done(String::new(), String::new(), 1)),
            }
        }
        _ => Err(Outcome::unported("not a read")),
    };
    if matches!(answer, Err(Outcome::Defer(_))) {
        return answer;
    }
    if let Some(init) = init {
        init.write(folder)?;
    }
    answer
}

/// A value Python raises on or this port does not hold, as the hand-over that says which.
#[expect(
    clippy::needless_pass_by_value,
    reason = "the error is mapped by value with `map_err`"
)]
fn deferred(error: Unsupported) -> Outcome {
    if error == traceback() {
        Outcome::byte_exact(TRACEBACK)
    } else {
        Outcome::unported(BEYOND)
    }
}

/// `load_state`: the state object, and the first use to write when there is no file. Anything that is not a state
/// is answered or handed over by [`state::bad_text`].
fn load_state(folder: &Path) -> Result<(Map<String, Value>, Option<first_use::Init>), Outcome> {
    let Some(text) = state::read_text(folder)? else {
        let memories = load_memories(folder, Scope::Global);
        let init = first_use::plan(folder, &memories)?;
        let judged: Vec<Value> = init.state.judged().into_iter().map(Value::from).collect();
        let fresh = json!({"judged": judged, "last_apply": null, "acked": 0, "offered": null});
        let Value::Object(fresh) = fresh else {
            return Err(unreadable_folders());
        };
        return Ok((fresh, Some(init)));
    };
    match parse(&text) {
        Ok(Some(Value::Object(state))) if matches!(state.get("judged"), Some(Value::Array(_))) => {
            Ok((state, None))
        }
        _ => Err(state::bad_text(&text)),
    }
}

/// `settle_verdicts.read_log`: the objects among the lines. A log that cannot be read is empty; one that is not UTF-8
/// is Python's `UnicodeDecodeError` (a refusal, exit 2); a line only Python's reader holds is handed over.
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
    let text = decode_utf8(bytes).map_err(|error| refusal(&error.message))?;
    let mut found = Vec::new();
    for line in universal_newlines(&text).split('\n') {
        match parse(line) {
            Ok(Some(Value::Object(entry))) => found.push((line.to_owned(), entry)),
            Ok(_) => {}
            Err(_) => {
                return defer_unported(
                    "a settle log line with NaN, Infinity, a number or escape out of range, or nesting too deep",
                );
            }
        }
    }
    Ok(found)
}

/// A value where Python ends in a traceback (`KeyError`, `TypeError`, `AttributeError`).
fn traceback() -> Unsupported {
    Unsupported::fixed(TRACEBACK)
}

/// A value Python handles that this port does not hold (an integer past 64 bits, a list's text).
fn odd() -> Unsupported {
    Unsupported::fixed(BEYOND)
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
        Value::Number(n) => n.as_f64().map(repr_float).ok_or_else(odd),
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
        Some(value) if !everything => integer(Some(value))?.ok_or_else(traceback)?,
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
        let text = |key: &str| entry.get(key).ok_or_else(traceback).and_then(shown);
        let claim = |key: &str| match entry.get("claims") {
            None => Ok(String::new()),
            Some(Value::Object(claims)) => claims.get(key).map_or(Ok(String::new()), shown),
            Some(_) => Err(traceback()),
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
