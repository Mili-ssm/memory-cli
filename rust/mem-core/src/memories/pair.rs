//! How a pair action of `settle apply` fails: the text Python prints for the exception and whether Python would
//! stop the command instead of turning it into a `failed` row (`verdicts._is_fatal`).

use crate::files::io_error;
use crate::memories::UpdateError;
use crate::py::PyError;
use std::path::Path;

/// Why a pair action (`merge_pair`, `supersede_pair`, `distinct_pair`) stopped after the writes that came before it.
pub struct PairFailure {
    /// The text Python prints for the exception.
    pub message: String,
    /// Python raises an exception that is neither `OSError` nor `ValueError`, which `settle apply` does not turn
    /// into a failed row: it logs what changed and stops (`verdicts._is_fatal`), or this port writes less than
    /// Python does ([`UpdateError::OnlyPython`]). Both need a record that changed after it was read, under the
    /// lock: the reads that decide native or Python ([`pair_deferral`]) parse the same files.
    pub raised: bool,
}

/// Whether Python's exception of this class is an `OSError` or a `ValueError` (`UnicodeDecodeError` is one).
pub(super) fn is_row_failure(name: &str) -> bool {
    matches!(
        name,
        "ValueError" | "UnicodeDecodeError" | "OSError" | "FileNotFoundError" | "PermissionError"
    )
}

pub(super) fn of_py(error: &PyError) -> PairFailure {
    PairFailure {
        message: error.message.clone(),
        raised: !is_row_failure(error.name),
    }
}

/// Python's text of the `OSError` a failed replace raises (`[Errno 36] File name too long: '<temporary file>'`),
/// rebuilt from the error `tempfile` wraps (`<strerror> (os error N) at path "<temporary file>"`); the text as it
/// is when it has no such shape.
fn oserror_text(error: &std::io::Error) -> String {
    let text = error.to_string();
    let errno = text
        .split_once("(os error ")
        .and_then(|(_, rest)| rest.split_once(')'))
        .and_then(|(number, _)| number.parse::<i32>().ok());
    let path = text
        .split_once(" at path \"")
        .and_then(|(_, rest)| rest.strip_suffix('"'));
    match (errno, path) {
        // `tempfile` prints the path with `{:?}`, which escapes `\` and `"` (every `\` of a Windows path).
        (Some(errno), Some(path)) => {
            let path = path.replace("\\\\", "\\").replace("\\\"", "\"");
            io_error(Path::new(&path), &std::io::Error::from_raw_os_error(errno)).message
        }
        _ => text,
    }
}

pub(super) fn of_update(error: &UpdateError) -> PairFailure {
    PairFailure {
        message: match error {
            UpdateError::Io(error) => oserror_text(error),
            other => other.to_string(),
        },
        raised: match error {
            UpdateError::Python(error) => !is_row_failure(error.name),
            UpdateError::Io(_) => false,
            UpdateError::OnlyPython(_) => true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{is_row_failure, of_py, of_update};
    use crate::memories::UpdateError;
    use crate::py::PyError;

    /// `tempfile`'s `{:?}` escapes are undone before `repr` quotes the path once, as Python does (errno 36 is
    /// ENAMETOOLONG on Linux only).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tempfile_error_reads_as_python_words_it() {
        use super::oserror_text;
        let error = std::io::Error::other(r#"File name too long (os error 36) at path "a\\b\"c""#);
        assert_eq!(
            oserror_text(&error),
            r#"[Errno 36] File name too long: 'a\\b"c'"#
        );
    }

    #[test]
    fn only_oserror_and_valueerror_make_a_row_failure() {
        for name in [
            "ValueError",
            "UnicodeDecodeError",
            "OSError",
            "FileNotFoundError",
            "PermissionError",
        ] {
            assert!(is_row_failure(name), "{name}");
        }
        assert!(!is_row_failure("YAMLError"));
        assert!(of_py(&PyError::new("YAMLError", "x")).raised);
        assert!(!of_py(&PyError::value("x")).raised);
        let io = UpdateError::Io(std::io::Error::other("x"));
        assert!(!of_update(&io).raised);
        assert!(of_update(&UpdateError::Python(PyError::new("YAMLError", "x"))).raised);
        assert!(of_update(&UpdateError::OnlyPython("x".to_owned())).raised);
    }
}
