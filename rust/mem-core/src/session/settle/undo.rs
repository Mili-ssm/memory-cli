//! `mem settle undo N` (`commands/memory/settle.py::_settle_undo`, `settle/verdicts.py::undo`): put back, in one
//! step, every record settling `N` changed.
//!
//! Python takes `.settle-lock`, then the store write lock, finds the settling in `.settle-log`, checks every record
//! (its bytes are the ones the settling left, and the newest unused `.curation-log` entry is the settling's own),
//! and only then restores them one by one and appends `{"undo": N, ...}` to `.settle-log`. It reads and writes no
//! state. The port does the same in the same order. What it cannot read as Python does (a log or entry with an
//! odd shape, a decision other than merge, supersede or distinct, a record it cannot read) is [`Outcome::Defer`],
//! decided from a read before the lock is opened; the read is repeated under the locks and a deferral there leaves
//! only the lock file, which Python takes too. A refusal is only answered under the locks.

use super::{integer, lock, read_log};
use crate::files::{io_error, is_file};
use crate::memories::{Logged, Outcome, defer_unported, done, last_logged, put_back, run_locked};
use crate::platform::file_journal::sha256_hex;
use crate::platform::safe_io;
use crate::py::json::value::PyValue;
use crate::session::settle::Request;
use crate::usage;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const DECISIONS: [&str; 3] = ["merge", "supersede", "distinct"];
const LOG_NAME: &str = ".settle-log";

/// A record the settling changed, as it must be restored.
struct Item {
    handle: String,
    path: PathBuf,
    logged: Logged,
}

/// What the command does: the records to put back, or the answer that refuses.
enum Planned {
    Refused(Outcome),
    Undo(Vec<Item>),
}

fn refuse(code: i32, message: &str) -> Planned {
    Planned::Refused(done(String::new(), format!("mem: {message}\n"), code))
}

/// Runs the command in the memories `folder`.
pub(super) fn run(folder: &Path, request: &Request, number: &str) -> Result<Outcome, Outcome> {
    // a refusal is answered under the locks, which Python takes first; only a hand-over is decided here
    if let Err(deferral @ Outcome::Defer(_)) = plan(folder, number) {
        return Err(deferral);
    }
    lock::held(folder, || {
        Ok(run_locked(request.env, || {
            under_lock(folder, request, number)
        }))
    })
}

/// What Python does with both locks held: read again, check, write, print.
fn under_lock(folder: &Path, request: &Request, number: &str) -> Result<Outcome, Outcome> {
    let items = match plan(folder, number)? {
        Planned::Refused(outcome) => return Ok(outcome),
        Planned::Undo(items) => items,
    };
    let stamp = usage::utc_now();
    let mut lines = Vec::new();
    let mut decision = String::new();
    for item in &items {
        decision.clone_from(&item.logged.action);
        if let Err(error) = put_back(&item.path, &item.handle, &item.logged, &stamp) {
            return Ok(done(String::new(), format!("mem: {}\n", error.message), 2));
        }
        lines.push(format!(
            "m:{}\trestored to before {decision} of settling {number}",
            item.handle
        ));
    }
    let log = folder.join(LOG_NAME);
    let entry = format!("{{\"undo\": {number}, \"date\": \"{}\"}}\n", request.today);
    if let Err(error) = safe_io::append_text(&log, &entry) {
        return Ok(done(
            String::new(),
            format!("mem: {}\n", io_error(&log, &error).message),
            2,
        ));
    }
    Ok(done(lines.join("\n") + "\n", String::new(), 0))
}

/// `_undoable` and `_checked_entry` over what is on disk. `Err` is a deferral.
fn plan(folder: &Path, number: &str) -> Result<Planned, Outcome> {
    let log = read_log(folder)?;
    let mut undone: HashMap<i128, &PyValue> = HashMap::new();
    for entry in &log {
        if let Some(target) = integer(entry.get("undo")) {
            undone.insert(target, entry.get("date").unwrap_or(&PyValue::Null));
        }
    }
    // a log holds no number past 128 bits ([`read_log`] hands such a line over), so none matches one
    let wanted = number.parse::<i128>().ok();
    let found = wanted.and_then(|wanted| {
        log.iter()
            .find(|entry| integer(entry.get("seq")) == Some(wanted))
    });
    let Some(entry) = found else {
        return Ok(refuse(2, &format!("no settling {number}")));
    };
    // Python words the refusals of a record with the number as the log holds it: `True`, not `1`
    if matches!(entry.get("seq"), Some(PyValue::Bool(_))) {
        return defer_unported("a settling numbered by a truth value");
    }
    if let Some(date) = wanted
        .and_then(|wanted| undone.get(&wanted))
        .filter(|date| date.truthy())
    {
        return Ok(refuse(
            2,
            &format!("settling {number} was already undone on {}", date.to_text()),
        ));
    }
    let files = match entry.get("files") {
        None => return Ok(nothing(number)),
        Some(files) if !files.truthy() => return Ok(nothing(number)),
        Some(PyValue::Dict(files)) => files,
        Some(_) => return defer_unported("a settling whose files are not a table"),
    };
    // a decision that is no text or no settling of ours matches no log entry: each record is refused as changed or unlogged
    let decision = entry
        .get("decision")
        .and_then(PyValue::as_text)
        .filter(|decision| DECISIONS.contains(decision));
    let mut items = Vec::new();
    for (handle, shas) in files {
        match checked(folder, number, decision, (handle, shas))? {
            Ok(item) => items.push(item),
            Err(refusal) => return Ok(refusal),
        }
    }
    Ok(Planned::Undo(items))
}

fn nothing(number: &str) -> Planned {
    refuse(
        1,
        &format!("settling {number} changed no record: nothing to undo"),
    )
}

/// A handle that names a file of the folder itself.
fn plain(handle: &str) -> bool {
    !handle.is_empty() && !handle.contains(['/', '\\', ':', '\0'])
}

/// `_checked_entry`: the record and its log entry, once both are as the settling left them; the refusal when not.
fn checked(
    folder: &Path,
    number: &str,
    decision: Option<&str>,
    (handle, shas): (&str, &PyValue),
) -> Result<Result<Item, Planned>, Outcome> {
    let (Some(before), Some(after)) = (
        shas.get("before").and_then(PyValue::as_text),
        shas.get("after").and_then(PyValue::as_text),
    ) else {
        return defer_unported("a settling whose hashes are not text");
    };
    if !plain(handle) {
        return Ok(Err(refuse(
            2,
            &format!(
                "settling {number} names a record outside the memory folder ({handle}): nothing was undone"
            ),
        )));
    }
    let path = folder.join(format!("{handle}.md"));
    let bytes = if is_file(&path) {
        let Ok(bytes) = std::fs::read(&path) else {
            return defer_unported("a record this port cannot read");
        };
        Some(bytes)
    } else {
        None
    };
    let Some(bytes) = bytes.filter(|bytes| sha256_hex(bytes) == after) else {
        return Ok(Err(refuse(
            2,
            &format!(
                "m:{handle} was changed again since settling {number}: nothing was undone; look at it with mem show m:{handle} and decide by hand"
            ),
        )));
    };
    drop(bytes);
    let own = last_logged(folder, handle)?.filter(|logged| {
        Some(logged.action.as_str()) == decision && sha256_hex(logged.before.as_bytes()) == before
    });
    Ok(match own {
        Some(logged) => Ok(Item {
            handle: handle.to_owned(),
            path,
            logged,
        }),
        None => Err(refuse(
            2,
            &format!(
                "the logged text of m:{handle} is not the one settling {number} wrote: nothing was undone"
            ),
        )),
    })
}

#[cfg(test)]
mod tests;
