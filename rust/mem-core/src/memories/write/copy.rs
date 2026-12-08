//! The copy a move leaves in the target project (`memories/move.py::_publish_copy`, `_publish`): the source file's
//! bytes in a temporary file beside the target, given `moved_from` and `moved_on`, then published under its final
//! name in one step that never overwrites, so the final name never holds a copy without them.

use super::{Memory, Scope, UpdateError, update};
use crate::files::{MAX_FILE_BYTES, io_error};
use crate::memories::load::read;
use crate::platform::{modes, safe_io};
use crate::yaml::Value;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

/// The temporary file beside `target`, holding the source bytes with the mode `mem remember` gives a record
/// (`0o666 & ~umask`, not the 0600 of a temporary file).
fn temporary(target: &Path, data: &[u8]) -> Result<std::path::PathBuf, String> {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = target.parent().unwrap_or(Path::new("."));
    let (mut file, path) = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(".tmp")
        .tempfile_in(folder)
        .and_then(|file| file.keep().map_err(|e| e.error))
        .map_err(|e| io_error(folder, &e).message)?;
    let written = modes::chmod_file(&file, 0o666 & !modes::umask())
        .and_then(|()| file.write_all(data))
        .and_then(|()| file.sync_all());
    drop(file);
    match written {
        Ok(()) => Ok(path),
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(io_error(&path, &e).message)
        }
    }
}

/// `_publish`: the finished temporary file under its final name; a file system without hard links gets an
/// exclusive create of the finished bytes. `Err` is Python's message.
fn publish(tmp: &Path, path: &Path, handle: &str) -> Result<(), String> {
    match std::fs::hard_link(tmp, path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(format!(
            "m:{handle} already exists at the target: not overwritten"
        )),
        Err(_) => {
            let fail = |file: &Path, e: std::io::Error| io_error(file, &e).message;
            let data =
                safe_io::read_bounded(tmp, MAX_FILE_BYTES, false).map_err(|e| e.to_string())?;
            let mut out = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        format!("m:{handle} already exists at the target: not overwritten")
                    } else {
                        fail(path, e)
                    }
                })?;
            out.write_all(&data).map_err(|e| fail(path, e))
        }
    }
}

/// `_publish_copy`: the copy of `source` at `target`, marked as coming from `came_from` today. The temporary file
/// is the only one removed. `Err` is the message Python prints after `mem: `.
///
/// # Errors
/// The text of the failure: the read, the rewrite of the frontmatter, the link or the create.
pub(in crate::memories) fn publish_copy(
    source: &Memory,
    target: &Path,
    came_from: &str,
    today: &str,
) -> Result<(), String> {
    let from = source.path.as_deref().unwrap_or(Path::new(""));
    let data = safe_io::read_bounded(from, MAX_FILE_BYTES, false).map_err(|e| e.to_string())?;
    let tmp = temporary(target, &data)?;
    let copy = read(&tmp, Scope::Project, "");
    let changes = [
        (
            "moved_from".to_owned(),
            Some(Value::Str(came_from.to_owned())),
        ),
        ("moved_on".to_owned(), Some(Value::Date(today.to_owned()))),
    ];
    let result = update(&copy, today, &changes)
        .map_err(|error| match error {
            UpdateError::Python(error) => error.message,
            other => other.to_string(),
        })
        .and_then(|_| publish(&tmp, target, &source.handle));
    let _ = std::fs::remove_file(&tmp);
    result
}
