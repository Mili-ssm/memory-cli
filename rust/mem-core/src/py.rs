//! Python semantics the record loaders must reproduce: `str.strip`, `str.splitlines` and `float`, with the error a
//! Python exception carries. Nothing here is general. Submodules: `chars` (`\w` and other character classes of Python 3.12), `quote` (`urllib.parse.unquote`), `dates` (`datetime.date.fromisoformat`), `json`
//! (`json.loads`), `repr` (`repr` of floats and strings), `textwrap` (`fill`), `html_text` (`html_to_text`: `html.parser` and `html.unescape`); the `repr` and `str` of a loaded value live in `yaml::python`.

pub mod chars;
pub mod dates;
pub mod html_text;
pub mod int;
pub mod json;
pub mod quote;
pub(crate) mod repr;
pub mod textwrap;

pub use repr::{repr, repr_float};

/// A Python exception as an error record carries it: its class name and message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyError {
    pub name: &'static str,
    pub message: String,
}

impl PyError {
    #[must_use]
    pub fn new(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            name,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn value(message: impl Into<String>) -> Self {
        Self::new("ValueError", message)
    }

    /// `f"{name}: {message}"` cut at its first line, the form of `Memory.error`.
    #[must_use]
    pub fn text(&self) -> String {
        first_line(&format!("{}: {}", self.name, self.message)).to_owned()
    }
}

/// A line boundary of `str.splitlines()`.
fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{1c}'..='\u{1e}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// `str.isspace` for one character: Unicode `White_Space` plus the ASCII separators U+001C to U+001F.
#[must_use]
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `len(text.split())`: the runs of non-space characters.
#[must_use]
pub fn word_count(text: &str) -> usize {
    text.split(is_space).filter(|word| !word.is_empty()).count()
}

/// `" ".join(text.split())`: runs of whitespace become one space, the ends are trimmed.
#[must_use]
pub fn squash(text: &str) -> String {
    text.split(is_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Python's text mode newlines: `\r\n` and a lone `\r` read as `\n`.
#[must_use]
pub fn universal_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// `str.strip()`.
#[must_use]
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// The whitespace `int()` and `float()` drop around a number: Unicode `White_Space` only, without the ASCII separators
/// U+001C to U+001F that `str.strip` also drops.
#[must_use]
pub fn strip_number(text: &str) -> &str {
    text.trim_matches(char::is_whitespace)
}

/// `float(text)` for the forms a clock pin takes: surrounding whitespace is ignored and single underscores may sit
/// between digits (`1_000.5`); `None` where Python raises `ValueError`.
#[must_use]
pub fn float(text: &str) -> Option<f64> {
    let text = strip_number(text);
    let bytes = text.as_bytes();
    let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    let underscored = |i: usize| i > 0 && digit(i - 1) && digit(i + 1);
    if bytes
        .iter()
        .enumerate()
        .any(|(i, &b)| b == b'_' && !underscored(i))
    {
        return None;
    }
    text.replace('_', "").parse().ok()
}

/// `str.splitlines()`: the lines without their boundaries, and no empty last line for a final boundary.
#[must_use]
pub fn splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if is_line_break(c) {
            lines.push(&text[start..i]);
            start = i + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|(_, next)| *next == '\n') {
                chars.next();
                start += 1;
            }
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// The number of items `str.splitlines()` returns (line boundaries as Python counts them).
#[must_use]
pub fn line_count(text: &str) -> usize {
    let mut count = 0;
    let mut in_line = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if is_line_break(c) {
            if c == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            count += 1;
            in_line = false;
        } else {
            in_line = true;
        }
    }
    count + usize::from(in_line)
}

/// `text.splitlines()[0]`, or an empty string for an empty text (Python would raise there; no caller reaches it).
#[must_use]
pub fn first_line(text: &str) -> &str {
    let end = text.find(is_line_break).unwrap_or(text.len());
    &text[..end]
}

/// An integer's digits are all zero.
#[must_use]
pub fn is_zero_int(digits: &str) -> bool {
    digits.trim_start_matches('-').bytes().all(|b| b == b'0')
}

/// `shlex.quote`.
#[must_use]
pub fn shlex_quote(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    }
}

#[cfg(test)]
mod tests {
    use super::{float, is_line_break, line_count, splitlines, squash, strip, universal_newlines};

    #[test]
    fn float_reads_what_python_float_reads() {
        for (text, want) in [
            ("1796544000", Some(1_796_544_000.0)),
            (" 1_000.5\n", Some(1000.5)),
            ("1e3", Some(1000.0)),
            ("-.5", Some(-0.5)),
            ("\u{1c}1.5", None),
            ("1.5\u{1f}", None),
            ("\u{85}1.5", Some(1.5)),
        ] {
            assert_eq!(float(text), want, "{text:?}");
        }
        for text in ["", "_1", "1_", "1__0", "1_.5", "1._5", "1 0", "0x10", "1,5"] {
            assert_eq!(float(text), None, "{text:?}");
        }
    }

    #[test]
    fn every_line_break_of_str_splitlines_splits() {
        for c in [
            '\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
            '\u{2029}',
        ] {
            assert!(is_line_break(c), "{c:?}");
            assert_eq!(splitlines(&format!("a{c}b")), ["a", "b"], "{c:?}");
        }
        for c in ['\t', ' ', '\u{1f}', '\u{a0}', '\u{200b}', 'x'] {
            assert!(!is_line_break(c), "{c:?}");
        }
    }

    #[test]
    fn splitlines_matches_python() {
        assert_eq!(splitlines("a\nb\n"), ["a", "b"]);
        assert_eq!(splitlines("a\r\nb\rc\u{c}d\u{2028}"), ["a", "b", "c", "d"]);
        assert_eq!(splitlines("\n\nx"), ["", "", "x"]);
        assert_eq!(splitlines(""), [] as [&str; 0]);
        assert_eq!(splitlines("x").len(), line_count("x"));
    }

    #[test]
    fn squash_and_newlines_match_python() {
        assert_eq!(squash(" a \u{2003}\tb\n\nc "), "a b c");
        assert_eq!(squash(""), "");
        assert_eq!(universal_newlines("a\r\nb\rc\n\r\r\n"), "a\nb\nc\n\n\n");
    }

    #[test]
    fn python_whitespace_and_lines() {
        assert_eq!(strip("\u{1c} a \u{2003}"), "a");
        assert_eq!(line_count("a\r\nb\u{2028}c\n"), 3);
        assert_eq!(line_count(""), 0);
    }
}
