//! Undoing a `mem-integrate` run (`undo.py`): a group is undone only while it is still the newest change of every file
//! it wrote.
//!
//! `mem restore <handle>` undoes the newest logged change of a file, not a named group, so `undo` first proves from
//! the curation log that the group is that newest change everywhere ([`newest_is_group`]) and only then calls it;
//! with a later change anywhere, nothing is restored. Groups go newest first; the first refusal stops the undo.

use super::log::{LogEntry, log_entries};
use super::state::{self, GroupRecord, Read, RunRecord};
use crate::platform::file_journal::sha256_hex;
use crate::py;
use std::collections::HashMap;
use std::path::Path;

/// What a `mem` call printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemDone {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// What an undo did: groups undone now, groups still to undo, and why it stopped.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UndoResult {
    pub undone: usize,
    pub remaining: usize,
    pub refusal: Option<String>,
    /// Group ids a hand `mem restore` had undone.
    pub already_restored: Vec<String>,
}

/// An undo that cannot go on and has not decided: the owner's files are left as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    pub text: String,
    /// Groups undone and marked before it stopped: they stay undone, and the caller reports them.
    pub undone: usize,
}

impl Stopped {
    fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            undone: 0,
        }
    }
}

fn entries(store: &Path) -> Result<Vec<LogEntry>, Stopped> {
    let all = log_entries(store).map_err(Stopped::new)?;
    Ok(all.into_iter().filter(|e| e.has_before).collect())
}

fn live(all: &[LogEntry]) -> Vec<&LogEntry> {
    all.iter().filter(|e| !e.cancelled).collect()
}

fn of_group<'a>(live: &[&'a LogEntry], group: &GroupRecord) -> Vec<&'a LogEntry> {
    live.iter()
        .copied()
        .filter(|e| e.group.as_deref() == Some(group.group_id.as_str()))
        .collect()
}

/// `newest_is_group`: `None` when every file the group wrote has that group's entry as its newest live log entry and
/// is still the text that entry left; otherwise the refusal, naming the file.
fn newest_is_group(store: &Path, all: &[LogEntry], group: &GroupRecord) -> Option<String> {
    let live = live(all);
    let id = &group.group_id;
    let newest: HashMap<&str, &LogEntry> = live.iter().map(|e| (e.handle.as_str(), *e)).collect();
    let written = of_group(&live, group);
    if written.is_empty() {
        return Some(format!("the curation log has no entry of group {id}"));
    }
    for entry in written {
        let handle = &entry.handle;
        if newest[handle.as_str()].group.as_deref() != Some(id.as_str()) {
            return Some(format!(
                "{handle} has a newer logged change than group {id}"
            ));
        }
        let Ok(bytes) = std::fs::read(store.join(handle)) else {
            return Some(format!(
                "{handle} is missing, so group {id} cannot be undone"
            ));
        };
        if Some(sha256_hex(&bytes)) != entry.after {
            return Some(format!("{handle} changed since group {id}"));
        }
    }
    None
}

/// `RESTORED.search`: `restored to before (\S+) of \S+ \((\d+) files\)`, the first match as (kind, files).
fn restored_line(output: &str) -> Option<(String, String)> {
    const HEAD: &str = "restored to before ";
    let word = |text: &str| -> usize { text.find(py::is_space).unwrap_or(text.len()) };
    let mut from = 0;
    while let Some(at) = output[from..].find(HEAD) {
        let rest = &output[from + at + HEAD.len()..];
        from += at + 1;
        let kind = &rest[..word(rest)];
        let Some(rest) = rest[kind.len()..].strip_prefix(" of ") else {
            continue;
        };
        let day = &rest[..word(rest)];
        let Some(rest) = rest[day.len()..].strip_prefix(" (") else {
            continue;
        };
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if !kind.is_empty()
            && !day.is_empty()
            && digits > 0
            && rest[digits..].starts_with(" files)")
        {
            return Some((kind.to_owned(), rest[..digits].to_owned()));
        }
    }
    None
}

/// What `mem restore` printed against what the group needs: `None` when it undid this group.
fn restore_verdict(
    done: &MemDone,
    handle: &str,
    group: &GroupRecord,
    expected: usize,
) -> Option<String> {
    let id = &group.group_id;
    if done.code != 0 {
        let shown = if done.stderr.is_empty() {
            &done.stdout
        } else {
            &done.stderr
        };
        return Some(format!(
            "mem restore {handle} failed, so group {id} may be partly restored: {}",
            py::strip(shown)
        ));
    }
    let same = restored_line(&done.stdout)
        .is_some_and(|(kind, files)| kind == group.kind && files.parse::<usize>() == Ok(expected));
    (!same).then(|| {
        format!(
            "mem restore {handle} undid another change instead of group {id} (a mem command changed it in between; \
             it printed: {:?}): check the log and restore by hand",
            py::strip(&done.stdout)
        )
    })
}

/// `_already_or_partial`: `(true, None)` when every log entry of the group is cancelled by a restore marker;
/// `(false, refusal)` when only some are; `(false, None)` when none is, or the log has no entry of the group.
fn already_or_partial(all: &[LogEntry], group: &GroupRecord) -> (bool, Option<String>) {
    let mine: Vec<&LogEntry> = all
        .iter()
        .filter(|e| e.group.as_deref() == Some(group.group_id.as_str()))
        .collect();
    let live: Vec<&str> = mine
        .iter()
        .filter(|e| !e.cancelled)
        .map(|e| e.handle.as_str())
        .collect();
    if mine.is_empty() || live.len() == mine.len() {
        return (false, None);
    }
    if live.is_empty() {
        return (true, None);
    }
    (
        false,
        Some(format!(
            "group {} is partly restored (a restore stopped half way); still live: {}; finish by hand with mem \
             restore <handle> for each, then run --undo again",
            group.group_id,
            live.join(", ")
        )),
    )
}

/// `_undo_group`: undoes or recognizes as restored one group and marks nothing; the refusal text or `None`.
fn undo_group(
    store: &Path,
    group: &GroupRecord,
    mem: &mut dyn FnMut(&[&str]) -> Result<MemDone, String>,
    result: &mut UndoResult,
) -> Result<Option<String>, Stopped> {
    let all = entries(store)?;
    let (restored, refusal) = already_or_partial(&all, group);
    if restored {
        result.already_restored.push(group.group_id.clone());
        return Ok(None);
    }
    if refusal.is_some() {
        return Ok(refusal);
    }
    if let Some(refusal) = newest_is_group(store, &all, group) {
        return Ok(Some(refusal));
    }
    let Some(handle) = group.handles.first() else {
        return Err(Stopped::new(format!(
            "group {} names no file",
            group.group_id
        )));
    };
    let expected = of_group(&live(&all), group).len();
    let done = mem(&["restore", handle]).map_err(Stopped::new)?;
    Ok(restore_verdict(&done, handle, group, expected))
}

/// `undo`: undoes the run's groups newest first, marking each in the record; a second call continues with the rest.
///
/// # Errors
/// [`Stopped`] when a file cannot be read as Python reads it or a write fails: the groups marked so far stay marked.
pub fn undo(
    store: &Path,
    folder: &Path,
    run_id: &str,
    mem: &mut dyn FnMut(&[&str]) -> Result<MemDone, String>,
) -> Result<UndoResult, Stopped> {
    let mut record: RunRecord =
        match state::read_record(folder, run_id).map_err(|e| Stopped::new(e.0))? {
            Read::Record(record) => record,
            Read::Missing => {
                return Ok(UndoResult {
                    refusal: Some(format!("no record of run {run_id}")),
                    ..UndoResult::default()
                });
            }
            Read::Odd(why) => {
                return Err(Stopped::new(format!(
                    "the record of run {run_id} is odd: {why}"
                )));
            }
        };
    let todo: Vec<usize> = (0..record.groups.len())
        .rev()
        .filter(|&i| !record.groups[i].undone)
        .collect();
    let mut result = UndoResult {
        remaining: todo.len(),
        ..UndoResult::default()
    };
    for index in todo {
        let group = record.groups[index].clone();
        let before = result.undone;
        let stopped = |stopped: Stopped| Stopped {
            undone: before,
            ..stopped
        };
        if let Some(refusal) = undo_group(store, &group, mem, &mut result).map_err(stopped)? {
            result.refusal = Some(refusal);
            return Ok(result);
        }
        record.groups[index].undone = true;
        state::write_record(folder, &record)
            .map_err(|e| Stopped::new(e.text()))
            .map_err(stopped)?;
        result.undone += 1;
        result.remaining -= 1;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::{MemDone, restored_line, undo};
    use crate::integrate::state::{GroupRecord, Read, RunRecord, read_record, write_record};
    use crate::platform::file_journal::sha256_hex;

    #[test]
    fn the_restore_line_is_found_anywhere_in_the_output() {
        let line = |text: &str| restored_line(text);
        assert_eq!(
            line("x\nrestored to before integrate of 2026-12-01 (3 files)\n"),
            Some(("integrate".into(), "3".into()))
        );
        assert_eq!(line("restored to before a of (1 files)"), None);
        assert_eq!(line("restored to before a of b (x files)"), None);
        assert_eq!(
            line("restored to before bad restored to before k of d (12 files)"),
            Some(("k".into(), "12".into()))
        );
    }

    fn world(after_matches: bool) -> (tempfile::TempDir, tempfile::TempDir) {
        let store = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(store.path().join("a.md"), "new").unwrap();
        let after = if after_matches {
            sha256_hex(b"new")
        } else {
            "other".into()
        };
        let entry =
            format!(r#"{{"handle": "a.md", "group": "g1", "before": "old", "after": "{after}"}}"#);
        std::fs::write(store.path().join(".curation-log"), format!("{entry}\n")).unwrap();
        let mut record = RunRecord::new("r1", "s");
        record.groups.push(GroupRecord {
            handles: vec!["a.md".into()],
            group_id: "g1".into(),
            kind: "integrate".into(),
            undone: false,
        });
        write_record(state.path(), &record).unwrap();
        (store, state)
    }

    #[test]
    fn a_group_is_restored_once_it_is_the_newest_change() {
        let (store, state) = world(true);
        let mut calls = Vec::new();
        let mut mem = |args: &[&str]| {
            calls.push(args.join(" "));
            Ok(MemDone {
                code: 0,
                stdout: "restored to before integrate of d (1 files)\n".into(),
                stderr: String::new(),
            })
        };
        let result = undo(store.path(), state.path(), "r1", &mut mem).unwrap();
        assert_eq!(
            (result.undone, result.remaining, result.refusal),
            (1, 0, None)
        );
        assert_eq!(calls, ["restore a.md"]);
        let Read::Record(record) = read_record(state.path(), "r1").unwrap() else {
            panic!("a record")
        };
        assert!(record.groups[0].undone);
    }

    #[test]
    fn a_changed_file_refuses_without_calling_mem() {
        let (store, state) = world(false);
        let mut mem = |_: &[&str]| -> Result<MemDone, String> { panic!("no restore") };
        let result = undo(store.path(), state.path(), "r1", &mut mem).unwrap();
        assert_eq!(
            result.refusal.as_deref(),
            Some("a.md changed since group g1")
        );
        assert_eq!((result.undone, result.remaining), (0, 1));
    }

    #[test]
    fn an_unknown_run_and_an_unreadable_log_are_stopped_not_guessed() {
        let (store, state) = world(true);
        let mut mem = |_: &[&str]| -> Result<MemDone, String> { panic!("no restore") };
        let missing = undo(store.path(), state.path(), "nope", &mut mem).unwrap();
        assert_eq!(missing.refusal.as_deref(), Some("no record of run nope"));
        let odd = r#"{"action": "restore", "handle": "a.md", "undone": true}"#;
        std::fs::write(store.path().join(".curation-log"), odd).unwrap();
        assert!(undo(store.path(), state.path(), "r1", &mut mem).is_err());
    }

    #[test]
    fn a_stop_after_some_groups_were_undone_says_how_many() {
        let (store, state) = world(true);
        std::fs::write(store.path().join("b.md"), "new").unwrap();
        let log = store.path().join(".curation-log");
        let second = format!(
            "{}{{\"handle\": \"b.md\", \"group\": \"g0\", \"before\": \"old\", \"after\": \"{}\"}}\n",
            std::fs::read_to_string(&log).unwrap(),
            sha256_hex(b"new")
        );
        std::fs::write(&log, second).unwrap();
        let Read::Record(mut record) = read_record(state.path(), "r1").unwrap() else {
            panic!("a record")
        };
        let mut older = record.groups[0].clone();
        (older.group_id, older.handles) = ("g0".into(), vec!["b.md".into()]);
        record.groups.insert(0, older);
        write_record(state.path(), &record).unwrap();
        // The first restore succeeds; then the log turns unreadable for the next group.
        let mut mem = |_: &[&str]| {
            let odd = r#"{"action": "restore", "handle": "a.md", "undone": true}"#;
            std::fs::write(&log, odd).unwrap();
            Ok(MemDone {
                code: 0,
                stdout: "restored to before integrate of d (1 files)\n".into(),
                stderr: String::new(),
            })
        };
        let stopped = undo(store.path(), state.path(), "r1", &mut mem).unwrap_err();
        assert_eq!(stopped.undone, 1);
    }
}
