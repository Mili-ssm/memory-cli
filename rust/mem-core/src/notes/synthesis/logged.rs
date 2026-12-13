//! The write of a command that changes several files after logging the undo (`commands/synthesis.py`
//! `_write_logged_changes`, `_logged_changes_unchanged`, `_synthesis_require_writable`), shared by `topics`,
//! `rename`, `remove` and `detach`.

use crate::files;
use crate::platform::{files as platform_files, safe_io};
use std::io;
use std::path::{Path, PathBuf};

/// One file of a command: its path and its bytes as they were read and as they will be written.
pub(super) struct Change {
    pub path: PathBuf,
    pub old: Vec<u8>,
    pub new: Vec<u8>,
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// `_synthesis_require_writable`: the refusal naming the files (or whose folder) that cannot be written.
pub(super) fn require_writable(changes: &[Change]) -> Result<(), String> {
    let locked: Vec<String> = changes
        .iter()
        .filter(|change| {
            let folder_writable = change.path.parent().is_some_and(platform_files::can_write);
            !platform_files::can_write(&change.path) || !folder_writable
        })
        .map(|change| name_of(&change.path))
        .collect();
    if locked.is_empty() {
        Ok(())
    } else {
        Err(format!("not writable: {}", locked.join(", ")))
    }
}

/// `_logged_changes_unchanged`: the refusal for a file that is not as it was read.
fn unchanged(changes: &[Change]) -> Result<(), String> {
    for change in changes {
        let now = std::fs::read(&change.path)
            .map_err(|error| files::io_error(&change.path, &error).message)?;
        if now != change.old {
            return Err(format!(
                "{} changed since it was read, so nothing was written: run the command again",
                name_of(&change.path)
            ));
        }
    }
    Ok(())
}

fn put_back_log(log: &Path, kept: Option<&[u8]>) {
    match kept {
        Some(bytes) => {
            let _ = safe_io::replace_file(log, bytes, None);
        }
        None => {
            let _ = std::fs::remove_file(log);
        }
    }
}

/// `_write_logged_changes`: log the undo with `write_log` (which appends to `log`), check every file is as it was
/// read, then swap each file from its old bytes to its new ones. A file that is not as it was read, or any failure,
/// puts every swapped file and `log` back as they were. The refusal is Python's message.
pub(super) fn write_logged(
    changes: &[Change],
    log: &Path,
    write_log: &dyn Fn() -> io::Result<()>,
) -> Result<(), String> {
    // `log.read_bytes() if log.exists() else None`: a log that exists but cannot be read stops the call before any
    // write, as Python's `OSError` does (a rollback must never delete a log it could not keep)
    let kept = match std::fs::read(log) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(files::io_error(log, &error).message),
    };
    write_log().map_err(|error| files::io_error(log, &error).message)?;
    let mut swapped = 0;
    let outcome = unchanged(changes).and_then(|()| {
        for change in changes {
            safe_io::replace_file(&change.path, &change.new, None)
                .map_err(|error| files::io_error(&change.path, &error).message)?;
            swapped += 1;
        }
        Ok(())
    });
    if outcome.is_err() {
        for change in &changes[..swapped] {
            let _ = safe_io::replace_file(&change.path, &change.old, None);
        }
        put_back_log(log, kept.as_deref());
    }
    outcome
}

#[cfg(test)]
mod tests;
