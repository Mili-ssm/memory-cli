//! `json.loads` of a state file as Python's `json` module reads it, for the files the engine writes and reads
//! defensively (the rules digest, the curation passes and marks, the fill attempts).

pub mod dump;
pub mod syntax;
pub mod value;

use serde_json::Value;
use std::fmt::Write as _;

/// A text Python's `json` reads and `serde_json` does not: `NaN`, `Infinity`, a lone surrogate escape, a number out
/// of range, or nesting deeper than 128. The caller defers to Python.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnlyPython;

/// The value of `text`; `Ok(None)` when it is not JSON for either reader (Python raises `ValueError` too).
///
/// # Errors
/// [`OnlyPython`] when `serde_json` fails on text Python reads.
pub fn parse(text: &str) -> Result<Option<Value>, OnlyPython> {
    match serde_json::from_str(text) {
        Ok(value) => Ok(Some(value)),
        Err(error) => {
            let lower = text.to_ascii_lowercase();
            let wider = text.contains("NaN")
                || text.contains("Infinity")
                || lower.contains("\\ud")
                || error.to_string().contains("out of range")
                || error.to_string().contains("recursion limit");
            if wider { Err(OnlyPython) } else { Ok(None) }
        }
    }
}

/// `jobs.read_json`-style reading of one file: its text when it is UTF-8, else nothing (Python's `read_text` fails).
#[must_use]
pub fn read_text(path: &std::path::Path) -> Option<String> {
    String::from_utf8(std::fs::read(path).ok()?).ok()
}

/// What `json.dumps` does with the characters outside printable ASCII.
#[derive(Debug, Clone, Copy)]
pub enum Mode {
    /// `ensure_ascii=False`: only quotes, backslashes and the C0 controls are escaped.
    Utf8,
    /// `ensure_ascii=True`: every other character is `\uXXXX`, one UTF-16 unit at a time.
    Ascii,
    /// [`Mode::Ascii`], except that a stand-in character of an invalid byte ([`surrogate_of`]) is the one lone
    /// surrogate Python holds there, as `surrogateescape` text dumps.
    AsciiSurrogateEscape,
}

/// The code point of the stand-in character of an invalid byte (0x80 to 0xFF) in a `surrogateescape` text.
pub const ESCAPE_BASE: u32 = 0x10_ff00;

/// The lone surrogate U+DC80..=U+DCFF that Python holds where `c` is the stand-in of an invalid byte, else `None`.
#[must_use]
pub fn surrogate_of(c: char) -> Option<u32> {
    let n = u32::from(c);
    (ESCAPE_BASE + 0x80..=ESCAPE_BASE + 0xff)
        .contains(&n)
        .then(|| 0xdc00 + (n - ESCAPE_BASE))
}

/// Appends `text` as `json.dumps` writes a string.
pub fn write_string(out: &mut String, text: &str, mode: Mode) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => match mode {
                Mode::Utf8 => out.push(c),
                Mode::Ascii => push_units(out, c),
                Mode::AsciiSurrogateEscape => match surrogate_of(c) {
                    Some(surrogate) => {
                        let _ = write!(out, "\\u{surrogate:04x}");
                    }
                    None => push_units(out, c),
                },
            },
        }
    }
    out.push('"');
}

fn push_units(out: &mut String, c: char) {
    let mut units = [0_u16; 2];
    for unit in c.encode_utf16(&mut units) {
        let _ = write!(out, "\\u{unit:04x}");
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, OnlyPython, parse, surrogate_of, write_string};

    #[test]
    fn what_only_python_reads_is_told_apart_from_what_nobody_reads() {
        assert!(parse("{\"a\": 1}").is_ok_and(|v| v.is_some()));
        assert_eq!(parse("{"), Ok(None));
        let deep = "[".repeat(200) + &"]".repeat(200);
        for text in ["NaN", "[Infinity]", "\"\\ud800\"", "1e999", "-1e999", &deep] {
            assert_eq!(parse(text), Err(OnlyPython), "{text}");
        }
    }

    /// `serde_json::Error::classify` calls both a number out of range and a syntax error `Syntax`, so `parse` reads
    /// the message. This pins the two messages it matches: a `serde_json` bump that rewords them fails here.
    #[test]
    fn the_serde_json_messages_parse_matches_are_pinned() {
        let message = |text: &str| {
            serde_json::from_str::<serde_json::Value>(text)
                .expect_err("not read")
                .to_string()
        };
        assert!(message("1e999").contains("out of range"));
        assert!(message(&("[".repeat(200) + &"]".repeat(200))).contains("recursion limit"));
        assert!(!message("{").contains("out of range"));
    }

    fn dumped(text: &str, mode: Mode) -> String {
        let mut out = String::new();
        write_string(&mut out, text, mode);
        out
    }

    #[test]
    fn strings_are_escaped_as_json_dumps_does() {
        let text = "a\"b\\c\n\r\t\u{8}\u{c}\u{1}\u{1f}\u{7f}\u{e9}\u{1f600}";
        assert_eq!(
            dumped(text, Mode::Utf8),
            "\"a\\\"b\\\\c\\n\\r\\t\\b\\f\\u0001\\u001f\u{7f}\u{e9}\u{1f600}\""
        );
        assert_eq!(
            dumped(text, Mode::Ascii),
            "\"a\\\"b\\\\c\\n\\r\\t\\b\\f\\u0001\\u001f\\u007f\\u00e9\\ud83d\\ude00\""
        );
    }

    #[test]
    fn the_stand_in_of_an_invalid_byte_follows_the_mode() {
        let text = "\u{10ffe9}\u{10ff7f}";
        assert_eq!(
            dumped(text, Mode::AsciiSurrogateEscape),
            "\"\\udce9\\udbff\\udf7f\""
        );
        assert_eq!(
            dumped(text, Mode::Ascii),
            "\"\\udbff\\udfe9\\udbff\\udf7f\""
        );
        assert_eq!(dumped(text, Mode::Utf8), format!("\"{text}\""));
    }

    #[test]
    fn the_stand_in_range_is_the_surrogate_escape_bytes() {
        assert_eq!(surrogate_of('\u{10ff80}'), Some(0xdc80));
        assert_eq!(surrogate_of('\u{10ffff}'), Some(0xdcff));
        assert_eq!(surrogate_of('\u{10ff7f}'), None);
        assert_eq!(surrogate_of('a'), None);
        assert_eq!(
            dumped("\u{10ff80}a\u{10ffff}", Mode::AsciiSurrogateEscape),
            "\"\\udc80a\\udcff\""
        );
    }
}
