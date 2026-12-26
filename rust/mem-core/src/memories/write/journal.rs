//! The curation log (`memories/journal.py::log_before`): each record file's text before an action changes it.

use super::super::model::Memory;
use crate::files::{decode_utf8, io_error, oserror_text};
use crate::platform::safe_io;
use crate::py::PyError;
use crate::py::json::{Mode, write_string};
use std::path::Path;

pub(in crate::memories) use crate::platform::store_write::CURATION_LOG;

/// `json.dumps` of an object whose values are all strings: `{"k": "v", ...}` and a newline.
fn object(pairs: &[(&str, &str)]) -> String {
    let mut out = String::from("{");
    for (i, (key, value)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write_string(&mut out, key, Mode::Utf8);
        out.push_str(": ");
        write_string(&mut out, value, Mode::Utf8);
    }
    out.push_str("}\n");
    out
}

/// The line `log_before` appends: `{"t": ..., "action": ..., "handle": ..., "before": ...}` and a newline.
fn line(now: &str, action: &str, handle: &str, before: &str) -> String {
    object(&[
        ("t", now),
        ("action", action),
        ("handle", handle),
        ("before", before),
    ])
}

/// The line `common._group_entries` writes for one file of a logged group: the file's text before the action and the
/// digest of its text after it, under one `group` id.
#[must_use]
pub fn group_line(
    now: &str,
    action: &str,
    (handle, group): (&str, &str),
    (before, after): (&str, &str),
) -> String {
    group_object(now, action, (handle, group), (before, after), None)
}

/// `group_line` for a file that was renamed: the hub-relative path it had before (`from`) ends the line.
#[must_use]
pub fn moved_group_line(
    now: &str,
    action: &str,
    (handle, group): (&str, &str),
    (before, after): (&str, &str),
    from: &str,
) -> String {
    group_object(now, action, (handle, group), (before, after), Some(from))
}

fn group_object(
    now: &str,
    action: &str,
    (handle, group): (&str, &str),
    (before, after): (&str, &str),
    from: Option<&str>,
) -> String {
    let mut pairs = vec![
        ("t", now),
        ("action", action),
        ("handle", handle),
        ("group", group),
        ("before", before),
        ("after", after),
    ];
    pairs.extend(from.map(|from| ("from", from)));
    object(&pairs)
}

/// The line `undo_marker_line` gives: the restore that used the log entry with this `key`.
fn marker(now: &str, handle: &str, key: &str) -> String {
    object(&[
        ("t", now),
        ("action", "restore"),
        ("handle", handle),
        ("undone", key),
    ])
}

/// `log_before` for the file at `path` (a record that is not a memory, such as a synthesis): append `before`, the
/// file's whole current text, to the `.curation-log` beside it, under `handle`. `now` is the stamp `usage::utc_stamp`
/// gives.
///
/// # Errors
/// The error of appending to the log, which the caller words with `files::io_error` on the log's path.
pub fn log_text_before(
    path: &Path,
    (handle, action): (&str, &str),
    before: &str,
    now: &str,
) -> std::io::Result<()> {
    let log = path.parent().unwrap_or(Path::new("")).join(CURATION_LOG);
    safe_io::append_text(&log, &text_line((handle, action), before, now))
}

/// The line [`log_text_before`] appends.
#[must_use]
pub fn text_line((handle, action): (&str, &str), before: &str, now: &str) -> String {
    line(now, action, handle, before)
}

/// `log_before`: append the file's whole current text to the `.curation-log` beside it, before an action changes
/// the file. `now` is the stamp `usage::utc_stamp` gives.
///
/// # Errors
/// The exception Python raises when the file cannot be read or decoded, or the log cannot be appended.
pub fn log_before(memory: &Memory, action: &str, now: &str) -> Result<(), PyError> {
    let path = memory
        .path
        .as_deref()
        .ok_or_else(|| PyError::new("ValueError", "the memory has no file"))?;
    let bytes = std::fs::read(path).map_err(|e| io_error(path, &e))?;
    let before = decode_utf8(bytes)?;
    let log = path.parent().unwrap_or(Path::new("")).join(CURATION_LOG);
    log_text_before(path, (&memory.handle, action), &before, now).map_err(|e| io_error(&log, &e))
}

/// `journal.restore`: put back the text a log entry holds, byte for byte, through a temporary file, then log that
/// the entry with `key` was used, in the log beside the file. `now` is the stamp `usage::utc_stamp` gives.
///
/// # Errors
/// The exception Python raises when the file cannot be replaced or the log cannot be appended.
pub(in crate::memories) fn restore(
    path: &Path,
    handle: &str,
    entry: (&str, &str),
    now: &str,
) -> Result<(), PyError> {
    restore_in(
        path,
        path.parent().unwrap_or(Path::new("")),
        handle,
        entry,
        now,
    )
}

/// [`restore`] for a record whose log is the one of `log_folder`, not the folder of the file (a note of the
/// store: its log sits at the store's root, under the note's path).
///
/// # Errors
/// As [`restore`].
pub(in crate::memories) fn restore_in(
    path: &Path,
    log_folder: &Path,
    handle: &str,
    (before, key): (&str, &str),
    now: &str,
) -> Result<(), PyError> {
    replace_text(path, before)?;
    log_undone(log_folder, handle, key, now)
}

/// `safe_io.replace_file(path, text.encode("utf-8"))`: the file gets exactly this text, through a temporary file.
///
/// # Errors
/// The exception Python raises when the file cannot be replaced.
pub(in crate::memories) fn replace_text(path: &Path, text: &str) -> Result<(), PyError> {
    safe_io::replace_file(path, text.as_bytes(), None).map_err(|e| {
        // the error of a temporary file wraps its cause: its text holds the errno and the temporary name
        let mut error = io_error(path, &e);
        if e.raw_os_error().is_none() {
            error.message = oserror_text(&e);
        }
        error
    })
}

/// `safe_io.append_text(log, undo_marker_line(handle, entry))`: the log of `log_folder` says the entry with `key`
/// was used by a restore.
///
/// # Errors
/// The exception Python raises when the log cannot be appended.
pub(in crate::memories) fn log_undone(
    log_folder: &Path,
    handle: &str,
    key: &str,
    now: &str,
) -> Result<(), PyError> {
    let log = log_folder.join(CURATION_LOG);
    safe_io::append_text(&log, &marker(now, handle, key)).map_err(|e| io_error(&log, &e))
}

#[cfg(test)]
mod tests {
    use super::{line, marker};

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_written_fails_with_the_errno_and_the_temporary_name() {
        use super::restore_in;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.md");
        std::fs::write(&file, "x").unwrap();
        let open = std::fs::metadata(dir.path()).unwrap().permissions();
        let mut shut = open.clone();
        shut.set_readonly(true);
        std::fs::set_permissions(dir.path(), shut).unwrap();
        let failed = restore_in(&file, dir.path(), "a", ("old", "k"), "t");
        std::fs::set_permissions(dir.path(), open).unwrap();
        let Err(error) = failed else {
            return; // the process may write anyway (root)
        };
        assert!(
            error.message.starts_with("[Errno 13] Permission denied: '")
                && error.message.contains(".a.md."),
            "{}",
            error.message
        );
    }

    #[test]
    fn the_line_is_json_dumps_without_ascii_escapes() {
        assert_eq!(
            line(
                "2026-12-06T08:00:00Z",
                "confirm",
                "a-b",
                "x\n\"é\"\u{1}\u{7f}😀\\\r\t"
            ),
            "{\"t\": \"2026-12-06T08:00:00Z\", \"action\": \"confirm\", \"handle\": \"a-b\", \"before\": \"x\\n\\\"é\\\"\\u0001\u{7f}😀\\\\\\r\\t\"}\n"
        );
    }

    #[test]
    fn the_undo_marker_is_json_dumps_of_its_four_keys() {
        assert_eq!(
            marker("2026-12-06T08:00:00Z", "a-é", "0123456789abcdef#1"),
            "{\"t\": \"2026-12-06T08:00:00Z\", \"action\": \"restore\", \"handle\": \"a-é\", \"undone\": \"0123456789abcdef#1\"}\n"
        );
    }
}
