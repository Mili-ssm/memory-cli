//! `undo STAMP` (`cmd_undo`, `undo_run`, `forget_run`): refused whole, with nothing written, unless every journaled
//! file that is not restored yet still holds what the run left in it. A file equal to its saved copy (or a created
//! one already gone) counts as restored, so an interrupted undo can be run again.

use super::NAME;
use super::journal::{as_python, before_name, digest, read_bytes, write_private};
use crate::driver::{jobs, refuse};
use mem_core::platform::safe_io;
use mem_core::platform::state_file::{self, StateFile};
use mem_core::platform::text_mode::{write_stderr, write_stdout};
use mem_core::py::json::Mode;
use mem_core::py::json::value::{PyValue, parse_value_wide};
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const FAILED: i32 = 1;
const UNREADABLE_JOURNAL: &str = "the journal cannot be read: nothing was changed";

/// What to put back at a path; `None` removes it.
type Restore = (PathBuf, Option<Vec<u8>>);

pub(super) fn command(folder: &Path, stamp: &OsStr) -> i32 {
    let Some(stamp) = stamp.to_str().filter(|text| is_stamp(text)) else {
        return refuse(NAME, "not a run stamp");
    };
    let run = folder.join("runs").join(stamp);
    if !run.is_dir() {
        return refuse(NAME, &format!("no run {stamp}"));
    }
    let lock = match jobs::take_lock(folder) {
        Ok(Some(lock)) => lock,
        Ok(None) => return fail("a run is going: try again later"),
        Err(error) => return fail(&error.text()),
    };
    let result = if run.join("undone").exists() {
        Ok(format!("run {stamp} was already undone"))
    } else {
        undo_and_forget(folder, &run)
    };
    drop(lock);
    match result {
        Ok(message) => {
            write_stdout(&format!("{NAME}: {message}\n"));
            0
        }
        Err(message) => fail(&message),
    }
}

fn fail(message: &str) -> i32 {
    write_stderr(&format!("{NAME}: {message}\n"));
    FAILED
}

/// `STAMP_RE` and the two folder names it would let through.
fn is_stamp(text: &str) -> bool {
    !matches!(text, "" | "." | "..")
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The undo, then, for a run of the pass (a fill run never touched its `seen.json`), the forgetting of it. The
/// pass's memory is read first: one that cannot be read refuses the undo before anything is written.
pub(super) fn undo_and_forget(folder: &Path, run: &Path) -> Result<String, String> {
    let forget = if run.join("fill").exists() {
        None
    } else {
        forgetting(folder, run)?
    };
    let todo = plan(run)?;
    restore(&todo)?;
    // Before the marker, unlike Python: a failed write here is retried by the next undo, which finds no marker.
    if let Some(text) = forget {
        let path = folder.join("seen.json");
        safe_io::replace_file(&path, text.as_bytes(), Some(0o600))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    let marker = run.join("undone");
    write_private(&marker, b"").map_err(|e| format!("cannot write {}: {e}", marker.display()))?;
    Ok(format!("undone: {} files", todo.len()))
}

/// The object in `path`, empty for a missing file or other JSON.
fn read_object(path: &Path) -> Result<Vec<(String, PyValue)>, String> {
    match state_file::read(path, parse_value_wide) {
        StateFile::Value(PyValue::Dict(pairs)) => Ok(pairs),
        StateFile::Missing | StateFile::Value(_) => Ok(Vec::new()),
        StateFile::Unusable(why) => Err(format!(
            "{}; nothing was changed",
            state_file::refusal(path.display(), &why)
        )),
    }
}

/// `forget_run`: the new text of `seen.json` (no fingerprint, no retry, none of the marks the run added), so the
/// next run does the work again; `None` when there is nothing to forget.
fn forgetting(folder: &Path, run: &Path) -> Result<Option<String>, String> {
    let mut seen = read_object(&folder.join("seen.json"))?;
    if seen.is_empty() {
        return Ok(None);
    }
    let added = read_object(&run.join("seen-added.json"))?;
    seen.retain(|(key, _)| key != "fingerprint" && key != "retry");
    let added = added.iter().find(|(key, _)| key == "marked");
    if let Some((_, PyValue::List(added))) = added {
        for (key, marks) in &mut seen {
            if key == "refused"
                && let PyValue::Dict(marks) = marks
            {
                marks.retain(|(mark, _)| !added.iter().any(|one| one.as_text() == Some(mark)));
            }
        }
    }
    Ok(Some(PyValue::dumps_pairs(
        &seen,
        Mode::AsciiSurrogateEscape,
    )))
}

/// `_journal_rows`: the last journal row of each file the run changed, in the order the files first appear.
fn journal_rows(run: &Path) -> Result<Vec<(String, PyValue)>, String> {
    let journal = run.join("journal.jsonl");
    if !journal.is_file() {
        return Err("this run has no journal: nothing to undo".to_owned());
    }
    let text = fs::read_to_string(&journal).map_err(|_| UNREADABLE_JOURNAL)?;
    let mut last: Vec<(String, PyValue)> = Vec::new();
    for line in mem_core::py::splitlines(&text) {
        let Ok(Some(row)) = parse_value_wide(line) else {
            return Err(UNREADABLE_JOURNAL.to_owned());
        };
        let file = match row.get("file") {
            Some(PyValue::Str(file)) => file.clone(),
            Some(PyValue::LoneStr(_)) => return Err(UNREADABLE_JOURNAL.to_owned()),
            _ => continue,
        };
        match last.iter_mut().find(|(known, _)| *known == file) {
            Some(slot) => slot.1 = row,
            None => last.push((file, row)),
        }
    }
    Ok(last)
}

/// Every step of the undo, checked before the first write.
fn plan(run: &Path) -> Result<Vec<Restore>, String> {
    let mut todo = Vec::new();
    for (file, row) in journal_rows(run)? {
        todo.extend(to_restore(run, &file, &row)?);
    }
    Ok(todo)
}

/// `_to_restore`: `None` when `file` is restored already.
fn to_restore(run: &Path, file: &str, row: &PyValue) -> Result<Option<Restore>, String> {
    let path = as_python(Path::new(file));
    // Only "not found" is a file that is gone (Python takes every read error for that): a file that cannot be read
    // may hold anything.
    let now = match fs::read(&path) {
        Ok(data) => Some(data),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            return Err(format!("cannot read {file}: {error}: nothing was changed"));
        }
    };
    let saved = if row.get("created").is_some_and(PyValue::truthy) {
        if now.is_none() {
            return Ok(None);
        }
        None
    } else {
        let name = before_name(&path.to_string_lossy());
        let Some(saved) = read_bytes(&run.join("before").join(name)) else {
            return Err(format!(
                "the saved copy of {file} is missing: nothing was changed"
            ));
        };
        if now.as_ref() == Some(&saved) {
            return Ok(None);
        }
        Some(saved)
    };
    let unchanged = match (row.get("hash"), digest(now.as_deref())) {
        (Some(PyValue::Str(left)), Some(found)) => *left == found,
        (None | Some(PyValue::Null), None) => true,
        _ => false,
    };
    if !unchanged {
        return Err(format!(
            "{file} changed since the run: nothing was changed. Undo the later change first (mem restore for a \
             memory), or leave the pass applied"
        ));
    }
    Ok(Some((path, saved)))
}

/// `_restore`: puts the files back and stops at the first failure.
fn restore(todo: &[Restore]) -> Result<(), String> {
    for (path, saved) in todo {
        let done = match saved {
            None => match fs::remove_file(path) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
            Some(saved) => safe_io::replace_file(path, saved, Some(0o600)),
        };
        done.map_err(|error| {
            format!(
                "cannot restore {}: {error}; run undo again to finish",
                path.display()
            )
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{command, is_stamp};
    use crate::driver::EXIT_USAGE;
    use std::ffi::OsStr;

    #[test]
    fn a_seen_file_that_cannot_be_read_refuses_the_undo() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("seen.json")).unwrap();
        let run = temp.path().join("runs/one");
        std::fs::create_dir_all(&run).unwrap();
        let refused = super::undo_and_forget(temp.path(), &run).unwrap_err();
        assert!(refused.contains("seen.json cannot be read"), "{refused}");
        assert!(!run.join("undone").exists());
    }

    #[test]
    fn a_stamp_names_one_folder_below_runs() {
        assert!(is_stamp("20260101-120000-12-fill"));
        for text in ["", ".", "..", "a/b", "a\\b", "a b", "é"] {
            assert!(!is_stamp(text), "{text:?}");
        }
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(command(temp.path(), OsStr::new("..")), EXIT_USAGE);
        assert_eq!(command(temp.path(), OsStr::new("none")), EXIT_USAGE);
    }
}
