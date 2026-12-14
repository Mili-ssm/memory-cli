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

use super::{deferred, integer, lock, read_log_lines, shown, truthy};
use crate::files::{io_error, is_file};
use crate::memories::{Logged, Outcome, defer_unported, done, last_logged, put_back, run_locked};
use crate::platform::file_journal::sha256_hex;
use crate::platform::safe_io;
use crate::session::settle::Request;
use crate::usage;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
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

/// `files` of a log line with the keys in the order Python's dict keeps them (`serde_json` sorts its maps).
struct Ordered(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Ordered {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Keys;
        impl<'de> Visitor<'de> for Keys {
            type Value = Ordered;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("an object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Ordered, M::Error> {
                let mut found: Vec<(String, Value)> = Vec::new();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    // a repeated key keeps its first place and takes the last value, as a dict does
                    match found.iter_mut().find(|(name, _)| *name == key) {
                        Some(slot) => slot.1 = value,
                        None => found.push((key, value)),
                    }
                }
                Ok(Ordered(found))
            }
        }
        deserializer.deserialize_map(Keys)
    }
}

#[derive(serde::Deserialize)]
struct Line {
    files: Ordered,
}

fn refuse(code: i32, message: &str) -> Planned {
    Planned::Refused(done(String::new(), format!("mem: {message}\n"), code))
}

/// Runs the command in the memories `folder`.
pub(super) fn run(folder: &Path, request: &Request, number: i128) -> Result<Outcome, Outcome> {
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
fn under_lock(folder: &Path, request: &Request, number: i128) -> Result<Outcome, Outcome> {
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
fn plan(folder: &Path, number: i128) -> Result<Planned, Outcome> {
    let unsupported = deferred;
    let log = read_log_lines(folder)?;
    let mut undone: HashMap<i64, Value> = HashMap::new();
    for (_, entry) in &log {
        if let Some(target) = integer(entry.get("undo")).map_err(unsupported)? {
            undone.insert(target, entry.get("date").cloned().unwrap_or(Value::Null));
        }
    }
    let mut found = None;
    for (line, entry) in &log {
        if matches!(entry.get("seq"), Some(Value::Bool(_))) {
            return defer_unported("a settling numbered by a truth value");
        }
        if integer(entry.get("seq"))
            .map_err(unsupported)?
            .map(i128::from)
            == Some(number)
        {
            found = Some((line, entry));
            break;
        }
    }
    let Some((line, entry)) = found else {
        return Ok(refuse(2, &format!("no settling {number}")));
    };
    let key = i64::try_from(number).ok();
    if let Some(date) = key
        .and_then(|key| undone.get(&key))
        .filter(|date| truthy(date))
    {
        let date = shown(date).map_err(unsupported)?;
        return Ok(refuse(
            2,
            &format!("settling {number} was already undone on {date}"),
        ));
    }
    match entry.get("files") {
        None => return Ok(nothing(number)),
        Some(files) if !truthy(files) => return Ok(nothing(number)),
        Some(Value::Object(_)) => {}
        Some(_) => return defer_unported("a settling whose files are not a table"),
    }
    let Some(decision) = entry.get("decision").and_then(Value::as_str) else {
        return defer_unported("a settling without a decision in text");
    };
    if !DECISIONS.contains(&decision) {
        return defer_unported("a settling of a decision other than merge, supersede or distinct");
    }
    let Ok(Line {
        files: Ordered(files),
    }) = serde_json::from_str(line)
    else {
        return defer_unported("a settling whose files this port cannot read in order");
    };
    let mut items = Vec::new();
    for (handle, shas) in &files {
        match checked(folder, number, decision, (handle, shas))? {
            Ok(item) => items.push(item),
            Err(refusal) => return Ok(refusal),
        }
    }
    Ok(Planned::Undo(items))
}

fn nothing(number: i128) -> Planned {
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
    number: i128,
    decision: &str,
    (handle, shas): (&str, &Value),
) -> Result<Result<Item, Planned>, Outcome> {
    let (Some(before), Some(after)) = (
        shas.get("before").and_then(Value::as_str),
        shas.get("after").and_then(Value::as_str),
    ) else {
        return defer_unported("a settling whose hashes are not text");
    };
    if !plain(handle) {
        return defer_unported("a settling that names a record outside the folder");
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
        logged.action == decision && sha256_hex(logged.before.as_bytes()) == before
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
