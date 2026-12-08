//! How Python words an `OSError` that `mem init` prints (`mem: {exc}`): `[Errno N] reason: 'path'`, and, for a
//! failed template copy, the `shutil.Error` list of `(source, target, reason)` tuples.

use std::fmt::Write;
use std::io::Error;
use std::path::Path;

/// `repr(text)` of a Python `str`: single quotes unless the text has one and no double quote; control characters
/// escaped.
pub(super) fn repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => match u32::from(c) {
                n @ 0..=0xff => drop(write!(out, "\\x{n:02x}")),
                n @ 0..=0xffff => drop(write!(out, "\\u{n:04x}")),
                n => drop(write!(out, "\\U{n:08x}")),
            },
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// `str(OSError(errno, strerror, path))`: `[Errno 13] Permission denied: '/x'`; the platform's own wording when the
/// error has no errno.
pub(super) fn os_error(error: &Error, path: &Path) -> String {
    let Some(code) = error.raw_os_error() else {
        return error.to_string();
    };
    let text = error.to_string();
    let reason = text
        .strip_suffix(&format!(" (os error {code})"))
        .unwrap_or(&text);
    format!("[Errno {code}] {reason}: {}", repr(&path.to_string_lossy()))
}

/// `str(shutil.Error(errors))`: the list of `(source, target, reason)` tuples.
pub(super) fn copy_errors(errors: &[(String, String, String)]) -> String {
    let tuples: Vec<String> = errors
        .iter()
        .map(|(from, to, why)| format!("({}, {}, {})", repr(from), repr(to), repr(why)))
        .collect();
    format!("[{}]", tuples.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_picks_quotes_and_escapes_like_python() {
        assert_eq!(repr("a b"), "'a b'");
        assert_eq!(repr("it's"), "\"it's\"");
        assert_eq!(repr("it's \"x\""), "'it\\'s \"x\"'");
        assert_eq!(repr("a\\b\n\t\u{1}\u{7f}é"), "'a\\\\b\\n\\t\\x01\\x7fé'");
    }

    /// POSIX codes: on Windows 13 is another error, and native `init` defers there.
    #[cfg(unix)]
    #[test]
    fn an_os_error_reads_as_python_words_it() {
        let error = Error::from_raw_os_error(13);
        assert_eq!(
            os_error(&error, Path::new("/s/x")),
            "[Errno 13] Permission denied: '/s/x'"
        );
        let other = Error::other("odd");
        assert_eq!(os_error(&other, Path::new("/s/x")), "odd");
    }

    #[test]
    fn the_copy_errors_are_a_list_of_tuples() {
        let one = (
            "/a".to_owned(),
            "/b".to_owned(),
            "[Errno 13] x: '/b'".to_owned(),
        );
        assert_eq!(
            copy_errors(&[one.clone(), one]),
            "[('/a', '/b', \"[Errno 13] x: '/b'\"), ('/a', '/b', \"[Errno 13] x: '/b'\")]"
        );
    }
}
