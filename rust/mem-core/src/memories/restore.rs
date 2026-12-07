//! `mem restore` of a memory (`commands/memory/moves.py::cmd_restore`, `_restore_text`, `_restore_memory_text`,
//! `memories/journal.py::restore`): put back the text a memory had before its newest logged change that no restore
//! has used yet, and log that it was used.
//!
//! Native for a project or global memory with a logged text. The undo of a move (a record with `moved_to` or
//! `moved_from`) and anything the log reading cannot answer exactly (`log`) go to Python; a synthesis (`s:`) or a
//! note is told apart by the caller, which knows the notes (`mem_core::notes`), before it asks for a memory.

mod log;

use super::Memory;
use super::command::Outcome;
use super::command::act::{Call, Command, Effect, Plan, refusal, run as act};
use crate::platform::safe_io::{self, SafeIoError};
use std::io::ErrorKind;
use std::path::Path;

const COMMAND: Command = Command {
    name: "restore",
    action: None,
    refuses_moved: false,
    takes_approval: false,
    undoes_failure: false,
};
const LOG_FILE: &str = ".curation-log";
/// `journal.LOG_TAIL_BYTES`: an append-only log is read from its tail, never whole.
const LOG_TAIL_BYTES: u64 = 4 * 1024 * 1024;

/// The log text beside the record; `Ok(None)` when there is none (Python reads that as no entry).
fn read_log(memory: &Memory) -> Result<Option<String>, Outcome> {
    let Some(folder) = memory.path.as_deref().and_then(Path::parent) else {
        return Err(Outcome::Defer("a memory with no file".to_owned()));
    };
    match safe_io::read_tail(&folder.join(LOG_FILE), LOG_TAIL_BYTES) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| Outcome::Defer("a log that is not UTF-8".to_owned())),
        Err(SafeIoError::Io(error)) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(Outcome::Defer("a log this port cannot read".to_owned())),
    }
}

/// `_restore_memory_text`: the plan, or the refusal Python gives.
fn plan(memory: &Memory) -> Result<Plan, Outcome> {
    if memory.moved_to.is_some() || memory.moved_from.is_some() {
        return Err(Outcome::Defer("the undo of a move".to_owned()));
    }
    let handle = &memory.handle;
    let found = match read_log(memory)? {
        Some(text) => {
            log::last_entry(&text, handle).map_err(|why| Outcome::Defer(why.to_owned()))?
        }
        None => None,
    };
    let Some(found) = found else {
        return Err(refusal(
            "",
            &format!("no logged text for m:{handle}: nothing to restore"),
        ));
    };
    let stderr = if found.skipped > 0 {
        format!(
            "mem: skipped {} unreadable lines in the curation log\n",
            found.skipped
        )
    } else {
        String::new()
    };
    if found.action == "move" || found.action == "unmove" {
        return Err(refusal(
            &stderr,
            &format!(
                "the last change to m:{handle} was a move: not replayed; to move it again run mem move m:{handle} --to <rel>"
            ),
        ));
    }
    Ok(Plan {
        effects: vec![Effect::Restore {
            before: found.before,
            key: found.key,
        }],
        stderr,
        notice: String::new(),
        lines: vec![format!(
            "m:{handle}\trestored to before {} of {}",
            found.action, found.day
        )],
    })
}

/// `mem restore`. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
#[must_use]
pub fn restore(call: &Call) -> Outcome {
    act(call, &COMMAND, plan)
}
