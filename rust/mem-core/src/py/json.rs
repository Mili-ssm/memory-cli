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

/// Stand-in floats for what `json.loads` reads as `nan`, `inf` and `-inf`: a number no log field names, which equals
/// nothing (as `nan` does) and is no integer, a text or a list.
const NAN_STAND_IN: &str = "1.5e-300";
const INF_STAND_IN: &str = "1.7e300";

/// [`parse`], reading too what only Python's `json` reads and a sane reader tolerates: `NaN`, `Infinity` and
/// `-Infinity` become stand-in floats and a lone surrogate escape becomes U+FFFD. A number out of the float range
/// and nesting past 128 stay [`OnlyPython`] (Python reads them, a log never holds them).
///
/// # Errors
/// [`OnlyPython`] for those two.
pub fn parse_wide(text: &str) -> Result<Option<Value>, OnlyPython> {
    match parse(text) {
        Err(OnlyPython) => match serde_json::from_str(&widen(text)) {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                let said = error.to_string();
                if said.contains("out of range") || said.contains("recursion limit") {
                    Err(OnlyPython)
                } else {
                    Ok(None)
                }
            }
        },
        done => done,
    }
}

/// Whether `text` holds a lone surrogate escape: [`parse_wide`] reads it as U+FFFD where Python keeps the surrogate,
/// so a caller that writes the value back must not trust it.
#[must_use]
pub fn has_lone_surrogate(text: &str) -> bool {
    let bytes = text.as_bytes();
    let (mut at, mut in_string) = (0, false);
    while at < bytes.len() {
        let b = bytes[at];
        if !in_string {
            in_string = b == b'"';
        } else if b == b'\\' {
            // an escape is two bytes (all of them ASCII); a `\u` one is six, and a high half with a low one after it
            // is a pair
            match (bytes.get(at + 1), unit_at(bytes, at + 2)) {
                (Some(b'u'), Some(u)) if (0xd800..0xe000).contains(&u) => {
                    let paired = (0xd800..0xdc00).contains(&u)
                        && bytes.get(at + 6..at + 8) == Some(b"\\u")
                        && unit_at(bytes, at + 8)
                            .is_some_and(|low| (0xdc00..0xe000).contains(&low));
                    if !paired {
                        return true;
                    }
                    at += 12;
                }
                _ => at += 2,
            }
            continue;
        } else {
            in_string = b != b'"';
        }
        at += 1;
    }
    false
}

/// The UTF-16 unit of the four hex digits of `bytes` at `at`, if they are four.
fn unit_at(bytes: &[u8], at: usize) -> Option<u32> {
    let digits = bytes.get(at..at + 4)?;
    digits
        .iter()
        .all(u8::is_ascii_hexdigit)
        .then(|| u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok())
        .flatten()
}

/// `text` with its non-standard constants and lone surrogate escapes replaced (only outside or inside strings as each
/// belongs).
fn widen(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let (mut at, mut in_string) = (0, false);
    while at < chars.len() {
        let c = chars[at];
        let rest: String = chars[at..].iter().take(9).collect();
        if in_string {
            if c == '\\' && chars.get(at + 1) == Some(&'u') {
                let unit = hex_unit(&chars, at + 2);
                let low_follows = chars.get(at + 6) == Some(&'\\')
                    && chars.get(at + 7) == Some(&'u')
                    && hex_unit(&chars, at + 8).is_some_and(|u| (0xdc00..0xe000).contains(&u));
                match unit {
                    Some(u) if (0xd800..0xdc00).contains(&u) && low_follows => {
                        out.extend(&chars[at..at + 12]);
                        at += 12;
                    }
                    Some(u) if (0xd800..0xe000).contains(&u) => {
                        out.push_str("\\ufffd");
                        at += 6;
                    }
                    _ => {
                        out.extend(&chars[at..(at + 2).min(chars.len())]);
                        at += 2;
                    }
                }
                continue;
            }
            if c == '\\' {
                out.extend(&chars[at..(at + 2).min(chars.len())]);
                at += 2;
                continue;
            }
            in_string = c != '"';
        } else if c == '"' {
            in_string = true;
        } else if let Some((word, stand_in)) = constant_at(&chars, at, &rest) {
            out.push_str(stand_in);
            at += word;
            continue;
        }
        out.push(c);
        at += 1;
    }
    out
}

/// The constant `NaN`, `Infinity` or `-Infinity` that starts at `at` as a whole token (its length and stand-in), as
/// Python reads it. `-NaN`, `1NaN` and `NaN1` are no tokens: Python raises, so they stay as written for `serde_json`
/// to refuse too.
fn constant_at(chars: &[char], at: usize, rest: &str) -> Option<(usize, &'static str)> {
    let (word, stand_in) = if rest.starts_with("NaN") {
        (3, NAN_STAND_IN)
    } else if rest.starts_with("-Infinity") {
        (9, "-1.7e300")
    } else if rest.starts_with("Infinity") {
        (8, INF_STAND_IN)
    } else {
        return None;
    };
    let glued = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.');
    let before = at.checked_sub(1).and_then(|i| chars.get(i));
    (!before.is_some_and(glued) && !chars.get(at + word).is_some_and(glued))
        .then_some((word, stand_in))
}

/// The UTF-16 unit of the four hex digits at `at`, if they are four.
fn hex_unit(chars: &[char], at: usize) -> Option<u32> {
    let digits: String = chars.get(at..at + 4)?.iter().collect();
    u32::from_str_radix(&digits, 16)
        .ok()
        .filter(|_| digits.chars().all(|d| d.is_ascii_hexdigit()))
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

/// Appends a text held as code points (a lone surrogate among them) as `json.dumps` writes it with `ensure_ascii`.
pub fn write_code_points(out: &mut String, points: &[u32]) {
    out.push('"');
    let mut plain = String::new();
    for &point in points {
        if let Some(c) = char::from_u32(point) {
            plain.push(c);
        } else {
            let escaped = std::mem::take(&mut plain);
            write_body(out, &escaped);
            let _ = write!(out, "\\u{point:04x}");
        }
    }
    write_body(out, &plain);
    out.push('"');
}

fn write_body(out: &mut String, text: &str) {
    let mut quoted = String::new();
    write_string(&mut quoted, text, Mode::Ascii);
    out.push_str(&quoted[1..quoted.len() - 1]);
}

fn push_units(out: &mut String, c: char) {
    let mut units = [0_u16; 2];
    for unit in c.encode_utf16(&mut units) {
        let _ = write!(out, "\\u{unit:04x}");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Mode, OnlyPython, has_lone_surrogate, parse, parse_wide, surrogate_of, widen,
        write_code_points, write_string,
    };

    #[test]
    fn what_only_python_reads_is_told_apart_from_what_nobody_reads() {
        assert!(parse("{\"a\": 1}").is_ok_and(|v| v.is_some()));
        assert_eq!(parse("{"), Ok(None));
        let deep = "[".repeat(200) + &"]".repeat(200);
        for text in ["NaN", "[Infinity]", "\"\\ud800\"", "1e999", "-1e999", &deep] {
            assert_eq!(parse(text), Err(OnlyPython), "{text}");
        }
    }

    /// Python reads `NaN`, `Infinity` and `-Infinity` as whole tokens and raises on `-NaN` and on a constant glued to
    /// other characters.
    #[test]
    fn a_constant_is_read_only_as_python_reads_it() {
        for text in [
            "{\"t\": NaN}",
            "{\"t\": Infinity}",
            "{\"t\": -Infinity}",
            "[NaN,Infinity]",
        ] {
            assert!(parse_wide(text).is_ok_and(|v| v.is_some()), "{text}");
        }
        for text in [
            "{\"t\": -NaN}",
            "[1NaN]",
            "[NaN1]",
            "[--Infinity]",
            "[1-Infinity]",
            "[InfinityInfinity]",
        ] {
            assert_eq!(parse_wide(text), Ok(None), "{text}");
        }
        assert!(parse_wide("[\"-NaN\"]").is_ok_and(|v| v.is_some()));
    }

    #[test]
    fn a_lone_surrogate_escape_is_told_apart_from_a_pair() {
        assert!(has_lone_surrogate("{\"a\": \"\\ud800\"}"));
        assert!(!has_lone_surrogate("{\"a\": \"\\ud83d\\ude00\"}"));
        assert!(!has_lone_surrogate("{\"a\": \"x\"}"));
        for (text, lone) in [
            (r#"["\uDC00"]"#, true),
            (r#"["\ud800\ud800\udc00"]"#, true),
            (r#"["\ud800x"]"#, true),
            (r#"["\ud800\u0041"]"#, true),
            (r#"["\ud800\uDFFF"]"#, false),
            (r#"["x\uD83D\uDE00y\ud800"]"#, true),
            (r#"["\\ud800"]"#, false),
            (r#"["\\\ud800"]"#, true),
            (r#"["\ud80"]"#, false),
            (r#"["\ud8zz"]"#, false),
            (r#"["\ud800"#, true),
            (r#"["\"#, false),
            (r#"\ud800 "\u00e9\ud7ff\ue000""#, false),
            ("[\"\u{e9}\\ud800\"]", true),
        ] {
            assert_eq!(has_lone_surrogate(text), lone, "{text}");
            assert_eq!(widen(text).contains("\\ufffd"), lone, "{text}");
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
    fn code_points_with_a_lone_surrogate_are_written_as_ensure_ascii_does() {
        let mut out = String::new();
        write_code_points(&mut out, &[0x61, 0xd800, 0x1_0000, 0x22, 0xdc80]);
        assert_eq!(out, r#""a\ud800\ud800\udc00\"\udc80""#);
    }

    #[test]
    fn the_stand_in_range_is_the_surrogate_escape_bytes() {
        assert_eq!(surrogate_of('\u{10ff80}'), Some(0xdc80));
        assert_eq!(surrogate_of('\u{10ffff}'), Some(0xdcff));
        assert_eq!(surrogate_of('\u{10ff7f}'), None);
        assert_eq!(surrogate_of('a'), None);
        // a real character of the old stand-in ranges is no surrogate
        assert_eq!(surrogate_of('\u{10f000}'), None);
        assert_eq!(surrogate_of('\u{10f480}'), None);
        assert_eq!(
            dumped("\u{10ff80}a\u{10ffff}", Mode::AsciiSurrogateEscape),
            "\"\\udc80a\\udcff\""
        );
    }
}
