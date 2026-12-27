//! `mem settle log`, `due`, `pending`, `undo` and `ack` (`commands/memory/settle.py`, `settle/verdicts.py`): the folder, the
//! read-only refusal and the dispatch they share.
//!
//! `log` and `due` read the settle state, and write it on first use as Python does (after the settle lines of the
//! store's `.gitignore`, see [`first_use`]); a state that cannot be read is answered with Python's words where they
//! are fixed ([`state::bad_text`]). Neither takes a lock or writes a usage line. A deferral is decided before any
//! write: what stays handed over is named where it is decided, and it is either a Python traceback (a log or state
//! value of another type, [`Outcome::Defer`] of kind byte-exact: the behavior is a crash, exit code 1 and a
//! traceback whose paths differ) or a JSON text this port's value model does not hold ([`PyValue`]: an integer past
//! 128 bits or a lone surrogate, except in the state `pending` rewrites, which holds both: unported). A state nested
//! past the bound of `syntax` is corrupt: refused. In the log, the verdicts and the state
//! the read commands load and the write commands (`pending`, `apply`) change and write back, `NaN`, the infinities, any
//! float, the booleans and integers to 128 bits are read and printed as Python does ([`state`]).
//! `pending` is in [`pending`], `undo` in [`undo`], `apply` in [`apply`], `ack` in [`ack`].

mod ack;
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
    self, Memory, Outcome, READ_ONLY_MEMORIES, Scope, Unsupported, done, in_read_only_store,
    load_memories,
};
use crate::py::json::value::{Beyond, PyValue, parse_value};
use crate::py::universal_newlines;
use state::refusal;
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub(super) use crate::platform::store_write::SETTLE_STATE as STATE_NAME;
pub(super) const LOG_NAME: &str = ".settle-log";
const TRACEBACK: &str = "a settle value of another type, where Python ends in a traceback";
const BEYOND: &str = "a settle value whose Python text or number this port does not hold";

/// The subcommand asked for.
#[derive(Debug, Clone, PartialEq)]
pub enum Subcommand<'a> {
    /// `settle log [--all]`.
    Log { all: bool },
    /// `settle due --minutes M`.
    Due { minutes: f64 },
    /// `settle pending [--json]`.
    Pending { json: bool },
    /// `settle undo N`: `N` as `str(int(word))` writes it, whatever its size.
    Undo { number: String },
    /// `settle apply --verdicts F`.
    Apply { verdicts: &'a str },
    /// `settle ack`.
    Ack,
}

/// What a settle subcommand is asked from.
pub struct Request<'a> {
    pub env: &'a Env,
    /// The store named by `--root` or the environment, when it is a folder.
    pub store: Option<&'a Path>,
    /// The working folder, for the project keys of a merge of records from sessions.
    pub cwd: &'a Path,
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
        return Ok(match &request.subcommand {
            Subcommand::Due { .. } => done(String::new(), String::new(), 1),
            Subcommand::Undo { .. } | Subcommand::Apply { .. } | Subcommand::Ack => done(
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
    match &request.subcommand {
        Subcommand::Pending { json } => pending::run(&folder, request, *json),
        Subcommand::Undo { number } => undo::run(&folder, request, number),
        Subcommand::Apply { verdicts } => apply::run(&folder, request, verdicts),
        Subcommand::Ack => ack::run(&folder),
        Subcommand::Log { .. } | Subcommand::Due { .. } => read(&folder, request),
    }
}

fn unreadable_folders() -> Outcome {
    done(
        String::new(),
        "mem: cannot tell the memories folder to settle: check MEM_STORE and MEM_MEMORIES\n"
            .to_owned(),
        2,
    )
}

/// The refusal of a log line or state value that cannot be read; `code` 1 where Python crashes on it.
fn damaged(code: i32) -> Outcome {
    done(
        String::new(),
        "mem: .settle-state.json or .settle-log in the global memories folder holds a value this command cannot use: repair or remove it by hand\n".to_owned(),
        code,
    )
}

/// `log` and `due`: the state (written first when there is none), then the answer; an answer that is an error still
/// comes after the first use, as in Python.
fn read(folder: &Path, request: &Request) -> Result<Outcome, Outcome> {
    let (state, init) = load_state(folder)?;
    let answer = match &request.subcommand {
        Subcommand::Log { all } => read_log(folder).and_then(|log| {
            let lines = listing(&state, &log, *all).map_err(deferred)?;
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
            match due(folder, &state, *minutes, request).map_err(deferred)? {
                Some(count) => Ok(done(format!("{count}\n"), String::new(), 0)),
                None => Ok(done(String::new(), String::new(), 1)),
            }
        }
        _ => Err(damaged(2)),
    };
    if let Some(init) = init {
        init.write(folder)?;
    }
    answer
}

/// A value Python raises on or this program does not hold, as its refusal.
#[expect(
    clippy::needless_pass_by_value,
    reason = "the error is mapped by value with `map_err`"
)]
fn deferred(error: Unsupported) -> Outcome {
    damaged(if error == traceback() { 1 } else { 2 })
}

/// `load_state`: the state object, and the first use to write when there is no file. Anything that is not a state
/// is refused by [`state::bad_text`].
fn load_state(folder: &Path) -> Result<(PyValue, Option<first_use::Init>), Outcome> {
    let Some(text) = state::read_text(folder)? else {
        let memories = load_memories(folder, Scope::Global);
        let init = first_use::plan(folder, &memories)?;
        let Ok(Some(fresh @ PyValue::Dict(_))) = parse_value(&init.state.dumps()) else {
            return Err(unreadable_folders());
        };
        return Ok((fresh, Some(init)));
    };
    match parse_value(&text) {
        Ok(Some(state @ PyValue::Dict(_)))
            if matches!(state.get("judged"), Some(PyValue::List(_))) =>
        {
            Ok((state, None))
        }
        _ => Err(state::bad_text(&text)),
    }
}

/// `settle_verdicts.read_log`: the objects among the lines. A log that cannot be read is empty; one that is not UTF-8
/// is Python's `UnicodeDecodeError` (a refusal, exit 2); a line whose value this program does not hold is refused.
fn read_log(folder: &Path) -> Result<Vec<PyValue>, Outcome> {
    let Ok(bytes) = std::fs::read(folder.join(LOG_NAME)) else {
        return Ok(Vec::new());
    };
    let text = decode_utf8(bytes).map_err(|error| refusal(&error.message))?;
    let mut found = Vec::new();
    for line in universal_newlines(&text).split('\n') {
        match parse_value(line) {
            Ok(Some(entry @ PyValue::Dict(_))) => found.push(entry),
            Ok(_) => {}
            Err(Beyond(why)) => {
                return Err(refusal(&format!(
                    "{LOG_NAME} holds a line that cannot be read ({why}): repair it by hand"
                )));
            }
        }
    }
    Ok(found)
}

/// A value where Python ends in a traceback (`KeyError`, `TypeError`, `AttributeError`).
fn traceback() -> Unsupported {
    Unsupported::fixed(TRACEBACK)
}

/// A value Python handles that this port does not hold (a set of judged stems that are not texts).
fn odd() -> Unsupported {
    Unsupported::fixed(BEYOND)
}

/// `isinstance(value, int)`, a boolean included.
fn integer(value: Option<&PyValue>) -> Option<i128> {
    value.and_then(PyValue::as_int)
}

/// The acknowledged number, a number Python compares a `seq` with.
enum Number {
    Int(i128),
    Float(f64),
}

impl Number {
    /// `seq <= self`, exact for an integer and a float alike.
    fn at_least(&self, seq: i128) -> bool {
        match *self {
            Number::Int(n) => seq <= n,
            Number::Float(f) if f.is_nan() => false,
            Number::Float(f) if f >= 1.8e38 => true,
            Number::Float(f) if f <= -1.8e38 => false,
            // an integer is at most `f` when it is at most the whole number below `f`
            #[expect(clippy::cast_possible_truncation, reason = "bounded just above")]
            Number::Float(f) => seq <= f.floor() as i128,
        }
    }
}

/// `settlings`' `undone`: the date of each `undo` entry, by the number it undoes.
fn undone_dates(log: &[PyValue]) -> HashMap<i128, &PyValue> {
    let mut undone = HashMap::new();
    for entry in log {
        if let Some(target) = integer(entry.get("undo")) {
            undone.insert(target, entry.get("date").unwrap_or(&PyValue::Null));
        }
    }
    undone
}

impl Number {
    /// `self < seq`: false for `NaN`, as in Python.
    fn below(&self, seq: i128) -> bool {
        !matches!(self, Number::Float(f) if f.is_nan()) && !self.at_least(seq)
    }
}

/// `listing`'s `state.get("acked", 0)`: a number, else Python's `TypeError`.
fn acked(value: Option<&PyValue>) -> Result<Number, Unsupported> {
    match value {
        None => Ok(Number::Int(0)),
        Some(PyValue::Float(f)) => Ok(Number::Float(*f)),
        Some(value) => integer(Some(value)).map(Number::Int).ok_or_else(traceback),
    }
}

/// `verdicts.listing`: one line per settling, the undone and acknowledged ones left out unless `everything`.
/// Python raises on a value of another type where this reads one (`KeyError`, `TypeError`, `AttributeError`):
/// that is [`Unsupported`], and the caller hands the call over.
fn listing(state: &PyValue, log: &[PyValue], everything: bool) -> Result<Vec<String>, Unsupported> {
    // Python compares with `acked` only when not listing everything
    let acked = if everything {
        Number::Int(0)
    } else {
        acked(state.get("acked"))?
    };
    let undone = undone_dates(log);
    let mut out = Vec::new();
    for entry in log {
        let Some(seq) = integer(entry.get("seq")) else {
            continue;
        };
        let undone = undone.get(&seq).filter(|date| date.truthy());
        if !everything && (acked.at_least(seq) || undone.is_some()) {
            continue;
        }
        let text = |key: &str| entry.get(key).ok_or_else(traceback).map(PyValue::to_text);
        let claim = |key: &str| match entry.get("claims") {
            None => Ok(String::new()),
            Some(claims @ PyValue::Dict(_)) => {
                Ok(claims.get(key).map_or_else(String::new, PyValue::to_text))
            }
            Some(_) => Err(traceback()),
        };
        let mark = match undone {
            Some(date) => format!("  (undone {})", date.to_text()),
            None => String::new(),
        };
        let shown = entry.get("seq").map_or_else(String::new, PyValue::to_text);
        out.push(format!(
            "{shown}\t{}\t{}\t{} | {}{mark}",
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
    state: &PyValue,
    minutes: f64,
    request: &Request,
) -> Result<Option<usize>, Unsupported> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "Python rounds an integer to a float the same way"
    )]
    let last = match state.get("last_apply") {
        Some(PyValue::Float(f)) => Some(*f),
        Some(number) => number.as_int().map(|n| n as f64),
        None => None,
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
fn judged(state: &PyValue) -> Result<HashSet<&str>, Unsupported> {
    let Some(PyValue::List(list)) = state.get("judged") else {
        return Err(odd());
    };
    list.iter()
        .map(|stem| stem.as_text().ok_or_else(odd))
        .collect()
}

#[cfg(test)]
mod tests;
