//! `mem restore` of a memory (`commands/memory/moves.py::cmd_restore`, `_restore_text`, `_restore_memory_text`,
//! `memories/journal.py::restore`): put back the text a memory had before its newest logged change that no restore
//! has used yet, and log that it was used.
//!
//! Native for a project or global memory with a logged text, and for the undo of a move (a record with `moved_to`
//! or `moved_from`: `unmove`). Anything the log reading cannot answer exactly (`log`) goes to Python; a synthesis (`s:`) or a
//! note is told apart by the caller, which knows the notes (`mem_core::notes`), before it asks for a memory.

mod log;
mod unmove;

pub(crate) use log::{Undone, entry_keys};

use super::command::act::{Call, Command, Effect, Plan, refusal, run as act};
use super::command::scope::Naming;
use super::command::{Outcome, done, refuse};
use super::{Memory, write};
use crate::platform::safe_io::{self, SafeIoError};
use crate::py::PyError;
use std::io::ErrorKind;
use std::path::Path;

const COMMAND: Command = Command {
    name: "restore",
    action: None,
    refuses_moved: false,
    takes_approval: false,
    undoes_failure: false,
    naming: Naming::GlobalFlag,
};
use crate::platform::store_write::CURATION_LOG as LOG_FILE;
/// `journal.LOG_TAIL_BYTES`: an append-only log is read from its tail, never whole.
const LOG_TAIL_BYTES: u64 = 4 * 1024 * 1024;

/// The log text in `folder`; `Ok(None)` when there is none (Python reads that as no entry).
fn read_log(folder: &Path) -> Result<Option<String>, Outcome> {
    match safe_io::read_tail(&folder.join(LOG_FILE), LOG_TAIL_BYTES) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| unreadable_log(folder, "it is not UTF-8")),
        Err(SafeIoError::Io(error)) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unreadable_log(folder, &error.to_string())),
    }
}

/// The refusal of a log that cannot be read: nothing is written.
fn unreadable_log(folder: &Path, why: &str) -> Outcome {
    refuse(&format!(
        "{} cannot be read ({why}): repair it by hand",
        folder.join(LOG_FILE).display()
    ))
}

/// The answer for a log reading that stopped: a hand-over to Python, or, for a lone surrogate (Python fails with a
/// traceback when it encodes the text to write), a refusal with nothing written.
fn from_log(why: &'static str) -> Outcome {
    if why == log::LONE_SURROGATE {
        return done(
            String::new(),
            "mem: a log entry holds text that cannot be written to a file (a lone surrogate escape); nothing was written.\n".to_owned(),
            1,
        );
    }
    Outcome::deferred(why)
}

/// `last_log_entry` for the handle's record in `folder`: the newest logged entry no restore has used.
fn last_entry(folder: &Path, handle: &str) -> Result<Option<log::Found>, Outcome> {
    match read_log(folder)? {
        Some(text) => log::last_entry(&text, handle).map_err(from_log),
        None => Ok(None),
    }
}

/// A logged entry as the settle undo checks and restores it.
pub struct Logged {
    /// The text of the file before the logged action.
    pub before: String,
    /// `str(entry["action"])`.
    pub action: String,
    /// `str(entry["t"])[:10]`.
    pub day: String,
    /// The unreadable lines of the log.
    pub skipped: usize,
    /// The entry belongs to a group action (a rename, unify or distinct of several files).
    pub grouped: bool,
    /// The group when it is text (a group of any other kind is [`Logged::grouped`] but goes to Python).
    pub group: Option<String>,
    /// The digest of the text the logged action left, when the entry has one as text.
    pub after: Option<String>,
    key: String,
}

/// A file of a group action that no restore has undone yet.
#[derive(Debug, PartialEq, Eq)]
pub struct GroupMember {
    /// The file the action changed, below the store.
    pub handle: String,
    /// Its text before the action.
    pub before: String,
    /// The digest of its text after the action, when the entry has one as text.
    pub after: Option<String>,
    /// Where the note was before a rename.
    pub from: Option<String>,
    /// The hash of its log line, which the undo marker names.
    pub key: String,
}

/// `records.last_log_entry` for the record `handle` in `folder`; `Defer` when the log is not read exactly as
/// Python reads it.
///
/// # Errors
/// The [`Outcome::Defer`] that hands the call to Python.
pub fn last_logged(folder: &Path, handle: &str) -> Result<Option<Logged>, Outcome> {
    Ok(last_entry(folder, handle)?.map(|found| Logged {
        before: found.before,
        action: found.action,
        day: found.day,
        skipped: found.skipped,
        grouped: found.grouped,
        group: found.group,
        after: found.after,
        key: found.key,
    }))
}

/// `_restore_group_members`: the files of `group` no restore has undone, oldest first, from the log in `folder`.
///
/// # Errors
/// The [`Outcome::Defer`] that hands the call to Python.
pub fn group_members(folder: &Path, group: &str) -> Result<Vec<GroupMember>, Outcome> {
    let Some(text) = read_log(folder)? else {
        return Ok(Vec::new());
    };
    log::group_members(&text, group).map_err(from_log)
}

/// `safe_io.replace_file(path, text)` of one member of a group undo.
///
/// # Errors
/// The exception Python raises when the file cannot be replaced.
pub fn replace_text(path: &Path, text: &str) -> Result<(), PyError> {
    write::replace_text(path, text)
}

/// The undo marker of one member: the log in `log_folder` says the entry with `member.key` was used.
///
/// # Errors
/// The exception Python raises when the log cannot be appended.
pub fn log_undone(log_folder: &Path, member: &GroupMember, now: &str) -> Result<(), PyError> {
    write::log_undone(log_folder, &member.handle, &member.key, now)
}

/// `journal.restore`: the record at `path` gets the logged text back and the log marks the entry as used. `now` is
/// the stamp of the marker (Python's real clock).
///
/// # Errors
/// The exception Python raises when the file cannot be replaced or the log cannot be appended.
pub fn put_back(path: &Path, handle: &str, logged: &Logged, now: &str) -> Result<(), PyError> {
    write::restore(path, handle, (&logged.before, &logged.key), now)
}

/// [`put_back`] for a record whose log sits in `log_folder` (a note of the store: the store's root, under the
/// note's path as the handle).
///
/// # Errors
/// As [`put_back`].
pub fn put_back_in(
    path: &Path,
    log_folder: &Path,
    handle: &str,
    logged: &Logged,
    now: &str,
) -> Result<(), PyError> {
    write::restore_in(path, log_folder, handle, (&logged.before, &logged.key), now)
}

/// `_restore_memory_text`: the plan, or the refusal Python gives.
fn plan(call: &Call, memory: &Memory) -> Result<Plan, Outcome> {
    if memory.moved_to.is_some() || memory.moved_from.is_some() {
        return unmove::plan(call, memory);
    }
    let handle = &memory.handle;
    let Some(folder) = memory.path.as_deref().and_then(Path::parent) else {
        return Err(refuse(&format!("m:{handle} has no file to restore")));
    };
    let found = last_entry(folder, handle)?;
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
    act(call, &COMMAND, |memory| plan(call, memory))
}
