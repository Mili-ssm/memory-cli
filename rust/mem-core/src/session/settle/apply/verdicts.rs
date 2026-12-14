//! The verdicts file `mem settle apply --verdicts F` reads before it takes any lock (`settle.py::_settle_apply`):
//! `json.loads(Path(F).read_text(encoding="utf-8"))`.
//!
//! The port reads the file as Python does ([`PyValue`]: booleans, `NaN`, the infinities, integers to 128 bits, a
//! repeated key) and words the refusals Python words: a file that cannot be opened or decoded, and JSON
//! `syntax::check` places. What the model does not hold (a lone surrogate, an integer past 128 bits) or Python
//! words by its version is [`Outcome::Defer`].

use crate::files::{decode_utf8, io_error};
use crate::memories::{Outcome, defer_unported, done};
use crate::py::json::syntax::{self, Check};
use crate::py::json::value::{self, Beyond, PyValue};
use crate::py::universal_newlines;
use std::path::{Component, Path, PathBuf};

/// What reading the file gave.
pub(super) enum Read {
    /// The JSON value (a list of rows when the file is well formed).
    Rows(PyValue),
    /// The answer Python gives for a file it cannot read.
    Unreadable(Outcome),
}

/// A path whose `repr` and normal form Python and this port print alike: plain characters (a `\\` too, which
/// `repr` doubles in both), and no start Python's `Path` keeps as two separators (`//x`, UNC `\\x`).
fn plain(arg: &str) -> bool {
    (!arg.starts_with("//") || arg.starts_with("///"))
        && !arg.starts_with("\\\\")
        && arg
            .chars()
            .all(|c| (c.is_ascii_graphic() || c == ' ') && !matches!(c, '\'' | '"'))
}

/// `Path(arg)` as Python prints and opens it: the components joined, `.` and empty parts and a trailing `/`
/// dropped, nothing left reading `.`.
fn normal(arg: &str) -> PathBuf {
    let path: PathBuf = Path::new(arg)
        .components()
        .filter(|part| !matches!(part, Component::CurDir))
        .collect();
    if path.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        path
    }
}

/// The refusal Python prints for a verdicts file it cannot read: `mem: cannot read the verdicts: {why}`, exit 2.
fn cannot_read(why: &str) -> Read {
    Read::Unreadable(done(
        String::new(),
        format!("mem: cannot read the verdicts: {why}\n"),
        2,
    ))
}

/// Reads the verdicts named by `arg`.
///
/// # Errors
/// [`Outcome::Defer`] for a file the port does not read exactly as Python does.
pub(super) fn read(arg: &str) -> Result<Read, Outcome> {
    let path = normal(arg);
    let plain = plain(arg);
    // Python opens `Path(arg)`: another form of a path with unusual characters is not normalized here.
    if !plain && path.as_os_str() != arg {
        return defer_unported("a verdicts path Python words with its own repr or normal form");
    }
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if plain => return Ok(cannot_read(&io_error(&path, &error).message)),
        Err(_) => {
            return defer_unported("a verdicts path whose failure Python words with its own repr");
        }
    };
    let text = match decode_utf8(bytes) {
        Ok(text) => universal_newlines(&text),
        Err(error) => return Ok(cannot_read(&error.message)),
    };
    match syntax::check(&text) {
        Check::Refused(why) => return Ok(cannot_read(&why)),
        Check::Beyond(why) => return defer_unported(why),
        Check::Valid => {}
    }
    match value::build(&text) {
        Ok(rows) => Ok(Read::Rows(rows)),
        Err(Beyond(why)) => defer_unported(why),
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
    fn what_python_reads_is_read_as_it_does() {
        for text in [
            "NaN",
            "[Infinity, true, false]",
            "[{\"a\": 1, \"a\": 2}]",
            "[1e999]",
        ] {
            let (_folder, arg) = file(text);
            assert!(matches!(read(&arg), Ok(Read::Rows(_))), "{text:?}");
        }
    }

    #[test]
    fn a_list_of_rows_is_read() {
        let (_folder, arg) = file("[{\"a\": \"x\", \"n\": 1}]\n");
        assert!(matches!(read(&arg), Ok(Read::Rows(_))));
    }

    fn refusal(text: &str) -> String {
        let (_folder, arg) = file(text);
        let Ok(Read::Unreadable(Outcome::Done { stderr, code, .. })) = read(&arg) else {
            panic!("not answered: {text:?}");
        };
        assert_eq!(code, 2);
        stderr
    }

    #[test]
    fn what_only_pythons_value_model_holds_is_deferred() {
        for text in [
            "[\"\\ud800\"]",
            "[99999999999999999999999999999999999999999]",
            "[1,]",
        ] {
            let (_folder, arg) = file(text);
            assert!(matches!(read(&arg), Err(Outcome::Defer(_))), "{text:?}");
        }
    }

    #[test]
    fn the_json_python_refuses_is_worded_as_it_does() {
        for (text, why) in [
            (
                "\u{feff}[]",
                "Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)",
            ),
            ("[", "Expecting value: line 1 column 2 (char 1)"),
            ("", "Expecting value: line 1 column 1 (char 0)"),
            (
                "[1\r\n2]",
                "Expecting ',' delimiter: line 2 column 1 (char 3)",
            ),
        ] {
            assert_eq!(
                refusal(text),
                format!("mem: cannot read the verdicts: {why}\n")
            );
        }
    }

    #[test]
    fn a_file_that_is_no_text_or_no_file_is_worded_as_python_does() {
        let folder = tempfile::tempdir().expect("tempdir");
        let path = folder.path().join("raw.json");
        std::fs::write(&path, [b'[', 0xff]).expect("written");
        let Ok(Read::Unreadable(Outcome::Done { stderr, .. })) =
            read(path.to_str().expect("utf-8"))
        else {
            panic!("not answered");
        };
        assert_eq!(
            stderr,
            "mem: cannot read the verdicts: 'utf-8' codec can't decode byte 0xff in position 1: invalid start byte\n"
        );
        #[cfg(unix)]
        {
            let Ok(Read::Unreadable(Outcome::Done { stderr, .. })) =
                read(folder.path().to_str().expect("utf-8"))
            else {
                panic!("not answered");
            };
            assert!(stderr.contains("[Errno 21] Is a directory: '"), "{stderr}");
        }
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
    }

    #[test]
    #[cfg(unix)]
    fn a_path_is_opened_and_worded_in_its_normal_form() {
        for (arg, shown) in [
            ("./no-such.json", "'no-such.json'"),
            ("a/./b/", "'a/b'"),
            (".", "'.'"),
            ("./", "'.'"),
            ("", "'.'"),
        ] {
            let Ok(Read::Unreadable(Outcome::Done { stderr, .. })) = read(arg) else {
                panic!("not answered: {arg:?}");
            };
            assert!(
                stderr.ends_with(&format!(": {shown}\n")),
                "{arg:?}: {stderr}"
            );
        }
        for arg in ["//x.json", "é/../x/"] {
            assert!(matches!(read(arg), Err(Outcome::Defer(_))), "{arg:?}");
        }
        let (_folder, arg) = file("[]");
        assert!(matches!(read(&format!("{arg}/")), Ok(Read::Rows(_))));
        let dotted = arg.replace("/v.json", "/./v.json");
        assert!(matches!(read(&dotted), Ok(Read::Rows(_))));
    }

    #[test]
    fn only_plain_paths_are_worded_here() {
        assert!(plain("a/b c.json"));
        assert!(plain("C:\\a\\b.json"));
        assert!(plain("./a.json"));
        assert!(!plain("//a.json"));
        assert!(plain("///a.json"));
        assert!(!plain("it's.json"));
        assert!(!plain("é.json"));
    }
}
