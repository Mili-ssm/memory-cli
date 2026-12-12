//! The verdicts file `mem settle apply --verdicts F` reads before it takes any lock (`settle.py::_settle_apply`):
//! `json.loads(Path(F).read_text(encoding="utf-8"))`.
//!
//! The port reads a file Python reads the same way (UTF-8, no byte order mark, JSON with unique keys whose
//! numbers fit 64 bits). Anything else is [`Outcome::Defer`]: Python words the error with its own exception text,
//! which the port reproduces only for a file that does not exist.

use crate::files::io_error;
use crate::memories::{Outcome, defer_unported, done};
use crate::py::universal_newlines;
use crate::session::settle::state::Json;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// What reading the file gave.
pub(super) enum Read {
    /// The JSON value (a list of rows when the file is well formed).
    Rows(Json),
    /// The answer Python gives for a file it cannot read.
    Unreadable(Outcome),
}

/// A path whose `repr` and normal form Python and this port print alike: plain characters (a `\\` too, which
/// `repr` doubles in both), no `./` start.
fn plain(arg: &str) -> bool {
    !arg.starts_with("./")
        && !arg.is_empty()
        && arg
            .chars()
            .all(|c| (c.is_ascii_graphic() || c == ' ') && !matches!(c, '\'' | '"'))
}

/// `Path(arg)` as Python prints it: the components joined, `.` and empty parts dropped.
fn normal(arg: &str) -> PathBuf {
    Path::new(arg)
        .components()
        .filter(|part| !matches!(part, Component::CurDir))
        .collect()
}

/// Reads the verdicts named by `arg`.
///
/// # Errors
/// [`Outcome::Defer`] for a file the port does not read exactly as Python does.
pub(super) fn read(arg: &str) -> Result<Read, Outcome> {
    let bytes = match std::fs::read(arg) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound && plain(arg) => {
            let text = io_error(&normal(arg), &error).message;
            return Ok(Read::Unreadable(done(
                String::new(),
                format!("mem: cannot read the verdicts: {text}\n"),
                2,
            )));
        }
        Err(_) => return defer_unported("a verdicts file Python words the failure of"),
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return defer_unported("verdicts that are not UTF-8");
    };
    if text.starts_with('\u{feff}') {
        return defer_unported("verdicts with a byte order mark");
    }
    match serde_json::from_str::<Json>(&universal_newlines(&text)) {
        Ok(rows) => Ok(Read::Rows(rows)),
        Err(_) => {
            defer_unported("verdicts JSON that Python words the error of or reads differently")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Read, plain, read};
    use crate::memories::Outcome;

    fn file(text: &str) -> (tempfile::TempDir, String) {
        let folder = tempfile::tempdir().expect("tempdir");
        let path = folder.path().join("v.json");
        std::fs::write(&path, text).expect("written");
        let arg = path.to_str().expect("utf-8").to_owned();
        (folder, arg)
    }

    #[test]
    fn a_list_of_rows_is_read() {
        let (_folder, arg) = file("[{\"a\": \"x\", \"n\": 1}]\n");
        assert!(matches!(read(&arg), Ok(Read::Rows(_))));
    }

    #[test]
    fn what_python_reads_differently_or_words_itself_is_deferred() {
        for text in [
            "NaN",
            "[Infinity]",
            "{\"a\": 1, \"a\": 2}",
            "[\"\\ud800\"]",
            "[1e999]",
            "\u{feff}[]",
            "[",
            "[true]",
            "",
        ] {
            let (_folder, arg) = file(text);
            assert!(matches!(read(&arg), Err(Outcome::Defer(_))), "{text:?}");
        }
        let folder = tempfile::tempdir().expect("tempdir");
        let path = folder.path().join("raw.json");
        std::fs::write(&path, [0xff, 0xfe]).expect("written");
        assert!(matches!(
            read(path.to_str().expect("utf-8")),
            Err(Outcome::Defer(_))
        ));
        assert!(matches!(
            read(folder.path().to_str().expect("utf-8")),
            Err(Outcome::Defer(_))
        ));
    }

    #[test]
    #[cfg(unix)]
    fn a_missing_file_is_answered_with_pythons_text() {
        let Ok(Read::Unreadable(Outcome::Done { stderr, code, .. })) =
            read("no-such-verdicts.json")
        else {
            panic!("not answered");
        };
        assert_eq!(code, 2);
        assert_eq!(
            stderr,
            "mem: cannot read the verdicts: [Errno 2] No such file or directory: 'no-such-verdicts.json'\n"
        );
        assert!(matches!(read("./no-such.json"), Err(Outcome::Defer(_))));
    }

    #[test]
    fn only_plain_paths_are_worded_here() {
        assert!(plain("a/b c.json"));
        assert!(plain("C:\\a\\b.json"));
        assert!(!plain("./a.json"));
        assert!(!plain("it's.json"));
        assert!(!plain("é.json"));
    }
}
