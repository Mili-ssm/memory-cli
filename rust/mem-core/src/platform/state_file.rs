//! The one reader of the JSON state files the background runs keep. A file that cannot be used is never taken for a
//! missing one: the caller would write over it, or pay for work that is already done.

use super::files::{RETRIES, RETRY_DELAY};
use crate::py::json::value::{Beyond, PyValue};
use std::fmt::Display;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::Duration;

/// `ERROR_SHARING_VIOLATION`.
const SHARING_VIOLATION: i32 = 32;

/// What a state file holds.
#[derive(Debug, Clone, PartialEq)]
pub enum StateFile {
    Missing,
    /// It is there and cannot be read, or is no JSON: why.
    Unusable(String),
    Value(PyValue),
}

/// The file at `path`, parsed with `parse`.
#[must_use]
pub fn read(path: &Path, parse: fn(&str) -> Result<Option<PyValue>, Beyond>) -> StateFile {
    let held = || read_held(cfg!(windows), RETRY_DELAY, || fs::read(path));
    // a folder in the file's place is refused too, and waiting changes nothing
    let bytes = match if path.is_dir() {
        fs::read(path)
    } else {
        held()
    } {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return StateFile::Missing,
        Err(error) => return StateFile::Unusable(error.to_string()),
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return StateFile::Unusable("not UTF-8".to_owned());
    };
    match parse(text) {
        Ok(Some(value)) => StateFile::Value(value),
        Ok(None) => StateFile::Unusable("not JSON".to_owned()),
        Err(beyond) => StateFile::Unusable(beyond.0.to_owned()),
    }
}

/// `read`; on Windows retried while another process holds the file it is replacing.
fn read_held(
    windows: bool,
    delay: Duration,
    mut read: impl FnMut() -> io::Result<Vec<u8>>,
) -> io::Result<Vec<u8>> {
    let mut left = if windows { RETRIES } else { 1 };
    loop {
        left -= 1;
        match read() {
            Err(error)
                if left > 0
                    && (error.kind() == ErrorKind::PermissionDenied
                        || error.raw_os_error() == Some(SHARING_VIOLATION)) =>
            {
                std::thread::sleep(delay);
            }
            other => return other,
        }
    }
}

/// What a caller says of an unusable file. Nothing writes over one, so the message says how to get out.
#[must_use]
pub fn refusal(name: impl Display, why: &str) -> String {
    format!("{name} cannot be read ({why}): delete it if this does not pass")
}

#[cfg(test)]
mod tests {
    use super::{RETRIES, SHARING_VIOLATION, StateFile, read, read_held};
    use crate::py::json::value::{PyValue, parse_value};
    use std::io;
    use std::time::Duration;

    #[test]
    fn a_file_held_for_a_moment_is_read_again_on_windows_only() {
        for (windows, held, reads) in [(true, 2, 3), (true, 99, RETRIES), (false, 99, 1)] {
            let mut calls = 0;
            let done = read_held(windows, Duration::ZERO, || {
                calls += 1;
                if calls > held {
                    return Ok(Vec::new());
                }
                Err(io::Error::from_raw_os_error(SHARING_VIOLATION))
            });
            assert_eq!((done.is_ok(), calls), (calls > held, reads));
        }
    }

    #[test]
    fn only_a_file_that_is_not_there_is_missing() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("state.json");
        assert_eq!(read(&path, parse_value), StateFile::Missing);
        std::fs::create_dir(&path).expect("a folder in place of the file");
        assert!(matches!(read(&path, parse_value), StateFile::Unusable(_)));
        std::fs::remove_dir(&path).expect("removed");
        for bytes in [&b""[..], b"{", b"\xff"] {
            std::fs::write(&path, bytes).expect("written");
            assert!(
                matches!(read(&path, parse_value), StateFile::Unusable(_)),
                "{bytes:?}"
            );
        }
        std::fs::write(&path, "[]").expect("written");
        assert_eq!(
            read(&path, parse_value),
            StateFile::Value(PyValue::List(Vec::new()))
        );
    }
}
