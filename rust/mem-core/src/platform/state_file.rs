//! The one reader of the JSON state files the background runs keep. A file that cannot be used is never taken for a
//! missing one: the caller would write over it, or pay for work that is already done.

use crate::py::json::value::{Beyond, PyValue};
use std::fmt::Display;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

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
    let bytes = match fs::read(path) {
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

/// What a caller says of an unusable file. Nothing writes over one, so the message says how to get out.
#[must_use]
pub fn refusal(name: impl Display, why: &str) -> String {
    format!("{name} cannot be read ({why}): delete it if this does not pass")
}

#[cfg(test)]
mod tests {
    use super::{StateFile, read};
    use crate::py::json::value::{PyValue, parse_value};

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
