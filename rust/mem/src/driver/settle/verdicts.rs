//! `read_verdicts` (`entry/settle.py`): whether the file the session wrote holds a JSON list, as `json.loads` reads
//! it. `serde_json` refuses what Python's reader accepts (`NaN`, `Infinity`, a lone surrogate escape, a number out of
//! range), so the text is checked against Python's grammar here and its value is never built.

use std::fs;
use std::path::Path;

/// Python refuses an integer literal of more than this many digits (`int` conversion limit).
const INT_DIGITS_LIMIT: usize = 4300;
/// Deeper than this is where Python's recursion limit may stop it: not decided here.
const DEPTH_LIMIT: usize = 500;

/// What `json.loads` makes of a text.
#[derive(Debug, PartialEq, Eq)]
enum Reading {
    List,
    /// Valid JSON that is not a list.
    Other,
    Invalid,
    /// Nested past [`DEPTH_LIMIT`]: Python may raise `RecursionError`, which this port does not tell apart.
    TooDeep,
}

/// `read_verdicts`: `Ok(None)` when `path` holds a JSON list; `Ok(Some(why))` the failure to record; `Err` for a
/// text nested too deep to judge (Python's answer depends on its recursion limit).
///
/// # Errors
/// A text nested past [`DEPTH_LIMIT`].
pub(super) fn read(path: &Path) -> Result<Option<&'static str>, ()> {
    if !path.is_file() {
        return Ok(Some("the session wrote no verdicts file"));
    }
    let Some(text) = fs::read(path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Ok(Some("the verdicts file is not valid JSON"));
    };
    match reading(&text) {
        Reading::List => Ok(None),
        Reading::Other => Ok(Some("the verdicts file is not a JSON list")),
        Reading::Invalid => Ok(Some("the verdicts file is not valid JSON")),
        Reading::TooDeep => Err(()),
    }
}

fn reading(text: &str) -> Reading {
    let mut scan = Scan {
        bytes: text.as_bytes(),
        at: 0,
    };
    scan.space();
    let list = scan.bytes.get(scan.at) == Some(&b'[');
    match scan.document() {
        Ok(()) if list => Reading::List,
        Ok(()) => Reading::Other,
        Err(Stop::Invalid) => Reading::Invalid,
        Err(Stop::TooDeep) => Reading::TooDeep,
    }
}

enum Stop {
    Invalid,
    TooDeep,
}

struct Scan<'a> {
    bytes: &'a [u8],
    at: usize,
}

/// An open container and whether it holds an element yet.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    List,
    Object,
}

impl Scan<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn word(&mut self, word: &str) -> Result<(), Stop> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(())
        } else {
            Err(Stop::Invalid)
        }
    }

    /// The whole text: one value with space around it. Containers use an explicit stack, not recursion.
    fn document(&mut self) -> Result<(), Stop> {
        let mut stack: Vec<Open> = Vec::new();
        'values: loop {
            self.space();
            // a value is expected here
            match self.peek().ok_or(Stop::Invalid)? {
                b'[' | b'{' => {
                    let list = self.peek() == Some(b'[');
                    self.at += 1;
                    if stack.len() >= DEPTH_LIMIT {
                        return Err(Stop::TooDeep);
                    }
                    stack.push(if list { Open::List } else { Open::Object });
                    self.space();
                    if self.eat(if list { b']' } else { b'}' }) {
                        stack.pop();
                    } else {
                        if !list {
                            self.key()?;
                        }
                        continue 'values;
                    }
                }
                _ => self.scalar()?,
            }
            // a value ended: close containers while their end follows
            loop {
                self.space();
                let Some(open) = stack.last().copied() else {
                    return if self.peek().is_none() {
                        Ok(())
                    } else {
                        Err(Stop::Invalid)
                    };
                };
                if self.eat(b',') {
                    self.space();
                    if open == Open::Object {
                        self.key()?;
                    }
                    continue 'values;
                }
                let close = if open == Open::List { b']' } else { b'}' };
                if !self.eat(close) {
                    return Err(Stop::Invalid);
                }
                stack.pop();
            }
        }
    }

    /// An object key and its colon.
    fn key(&mut self) -> Result<(), Stop> {
        self.string()?;
        self.space();
        if self.eat(b':') {
            Ok(())
        } else {
            Err(Stop::Invalid)
        }
    }

    fn scalar(&mut self) -> Result<(), Stop> {
        match self.peek().ok_or(Stop::Invalid)? {
            b'"' => self.string(),
            b't' => self.word("true"),
            b'f' => self.word("false"),
            b'n' => self.word("null"),
            b'N' => self.word("NaN"),
            b'I' => self.word("Infinity"),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(Stop::Invalid),
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
        }
        self.at - start
    }

    /// `-?(0|[1-9]\d*)(\.\d+)?([eE][-+]?\d+)?` and `-Infinity`; a literal that stops short leaves the rest for the
    /// caller to refuse, as Python's scanner does.
    fn number(&mut self) -> Result<(), Stop> {
        if self.eat(b'-') && self.peek() == Some(b'I') {
            return self.word("Infinity");
        }
        let whole = if self.eat(b'0') {
            1
        } else {
            match self.digits() {
                0 => return Err(Stop::Invalid),
                count => count,
            }
        };
        let mut integer = true;
        if self.peek() == Some(b'.') && self.bytes.get(self.at + 1).is_some_and(u8::is_ascii_digit)
        {
            self.at += 1;
            self.digits();
            integer = false;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            let mut ahead = self.at + 1;
            if matches!(self.bytes.get(ahead), Some(b'+' | b'-')) {
                ahead += 1;
            }
            if self.bytes.get(ahead).is_some_and(u8::is_ascii_digit) {
                self.at = ahead;
                self.digits();
                integer = false;
            }
        }
        if integer && whole > INT_DIGITS_LIMIT {
            return Err(Stop::Invalid);
        }
        Ok(())
    }

    /// A string with Python's strict rules: no control character, only the JSON escapes, `\u` and four hex digits
    /// (a lone surrogate is accepted).
    fn string(&mut self) -> Result<(), Stop> {
        if !self.eat(b'"') {
            return Err(Stop::Invalid);
        }
        loop {
            match self.peek().ok_or(Stop::Invalid)? {
                b'"' => {
                    self.at += 1;
                    return Ok(());
                }
                0..=0x1f => return Err(Stop::Invalid),
                b'\\' => {
                    self.at += 1;
                    match self.peek().ok_or(Stop::Invalid)? {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => self.at += 1,
                        b'u' => {
                            let hex = self.bytes.get(self.at + 1..self.at + 5);
                            if !hex.is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)) {
                                return Err(Stop::Invalid);
                            }
                            self.at += 5;
                        }
                        _ => return Err(Stop::Invalid),
                    }
                }
                _ => self.at += 1,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Reading, reading};

    #[test]
    fn what_python_reads_as_a_list_is_a_list() {
        for text in [
            "[]",
            " \n[1, 2.5e3, -0, true, false, null, \"a\\u00e9\\ud800\", {\"k\": [ ]}]\r\n",
            "[NaN, Infinity, -Infinity]",
            "[1e999, -1e999]",
            "[[[]]]",
        ] {
            assert_eq!(reading(text), Reading::List, "{text:?}");
        }
    }

    #[test]
    fn valid_json_that_is_no_list_is_other() {
        for text in ["{}", "{\"a\": NaN}", "1", "\"x\"", "null", " -Infinity "] {
            assert_eq!(reading(text), Reading::Other, "{text:?}");
        }
    }

    #[test]
    fn what_python_refuses_is_invalid() {
        let long = format!("[{}]", "9".repeat(4301));
        for text in [
            "",
            " ",
            "[",
            "[1,]",
            "[1 2]",
            "{\"a\":1,}",
            "{1: 2}",
            "[01]",
            "[1.]",
            "[.5]",
            "[+1]",
            "[nul]",
            "[\"a\nb\"]",
            "[\"\\x\"]",
            "[\"\\u12g4\"]",
            "[\"open]",
            "\u{feff}[]",
            "[] []",
            "[]x",
            "[1e]",
            "[-]",
            "['a']",
            &long,
        ] {
            assert_eq!(reading(text), Reading::Invalid, "{text:?}");
        }
        assert_eq!(
            reading(&format!("[{}]", "9".repeat(4300))),
            Reading::List,
            "the limit itself reads"
        );
    }

    #[test]
    fn a_text_nested_too_deep_is_not_judged() {
        let deep = "[".repeat(600) + &"]".repeat(600);
        assert_eq!(reading(&deep), Reading::TooDeep);
        let fine = "[".repeat(400) + &"]".repeat(400);
        assert_eq!(reading(&fine), Reading::List);
    }
}
