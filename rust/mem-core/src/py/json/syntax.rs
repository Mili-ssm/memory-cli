//! The text of the error `json.loads` raises for a text it refuses (`JSONDecodeError`: `msg: line L column C (char
//! P)`), as `CPython`'s C scanner (`_json.c`) words and places it. Only the grammar is walked: no value is built,
//! so a text Python reads and `serde_json` does not (`NaN`, a lone surrogate, a repeated key) is [`Check::Valid`].
//!
//! Positions count characters of the text after universal newlines, as `str` indexes do.
//!
//! Not worded here: an error whose text depends on the Python version (a comma before a closing bracket reads
//! `Illegal trailing comma ...` from 3.13 on, `Expecting value` or `Expecting property name ...` before), and the
//! ones that depend on a setting or the stack (an integer of more than 4300 digits, nesting past the recursion limit).

/// An integer literal of more than this many digits makes `int` raise (`sys.get_int_max_str_digits`).
const INT_DIGITS_LIMIT: usize = 4300;
/// The deepest nesting this port reads. Python reads several thousand levels, so a deeper text is read by Python and
/// refused here (a state that deep is corrupt). The check, the reader and the writers keep the nesting on the heap, so the
/// bound is a policy, not a stack size (see `a_text_at_the_bound_is_handled_on_a_quarter_mebibyte_stack` in `value`).
const DEPTH_LIMIT: usize = 1000;
/// The reason [`Check::Beyond`] gives for nesting past [`DEPTH_LIMIT`].
pub const TOO_DEEP: &str = "nesting deeper than this port judges";

/// What Python's `json.loads` makes of a text, as far as this port can tell.
#[derive(Debug, PartialEq, Eq)]
pub enum Check {
    /// Python reads it.
    Valid,
    /// Python raises `JSONDecodeError` with this text.
    Refused(String),
    /// Python refuses it in words that depend on its version or settings; the reason says which.
    Beyond(&'static str),
}

/// `json.loads(text)` up to the value: whether Python reads `text`, and else its error.
#[must_use]
pub fn check(text: &str) -> Check {
    if text.starts_with('\u{feff}') {
        return refused(text, "Unexpected UTF-8 BOM (decode using utf-8-sig)", 0);
    }
    let mut scan = Scan {
        chars: text.chars().collect(),
        at: 0,
    };
    scan.space();
    let result = scan.value().and_then(|()| {
        scan.space();
        if scan.at == scan.chars.len() {
            Ok(())
        } else {
            Err(Stop::At("Extra data", scan.at))
        }
    });
    match result {
        Ok(()) => Check::Valid,
        Err(Stop::At(message, at)) => refused(text, message, at),
        Err(Stop::Beyond(why)) => Check::Beyond(why),
    }
}

/// `JSONDecodeError.__init__`: the message with the line and column of the character index `at`.
fn refused(text: &str, message: &str, at: usize) -> Check {
    let before: Vec<char> = text.chars().take(at).collect();
    let line = before.iter().filter(|c| **c == '\n').count() + 1;
    let column = match before.iter().rposition(|c| *c == '\n') {
        Some(last) => at - last,
        None => at + 1,
    };
    Check::Refused(format!(
        "{message}: line {line} column {column} (char {at})"
    ))
}

enum Stop {
    At(&'static str, usize),
    Beyond(&'static str),
}

/// The closing bracket of an open container.
#[derive(Clone, Copy)]
struct Close(char);

struct Scan {
    chars: Vec<char>,
    at: usize,
}

impl Scan {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.at += 1;
        }
    }

    fn starts_with(&self, word: &str) -> bool {
        word.chars()
            .enumerate()
            .all(|(offset, c)| self.chars.get(self.at + offset) == Some(&c))
    }

    fn expect(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        self.at += usize::from(found);
        found
    }

    /// `scan_once`: one value from `at`; an error where no value starts is `Expecting value` there.
    ///
    /// The containers still open are a stack on the heap, so the depth of a text costs no stack, whatever the size of
    /// a frame in a build.
    fn value(&mut self) -> Result<(), Stop> {
        let mut open: Vec<Close> = Vec::new();
        loop {
            let start = self.at;
            let complete = match self.peek() {
                Some('"') => {
                    self.at += 1;
                    self.string(start)?;
                    true
                }
                Some('{') => self.open(&mut open, '}')?,
                Some('[') => self.open(&mut open, ']')?,
                _ => {
                    self.scalar(start)?;
                    true
                }
            };
            if !complete {
                continue;
            }
            // a value is complete: the innermost open container ends or goes on to its next element
            loop {
                let Some(&close) = open.last() else {
                    return Ok(());
                };
                self.space();
                if self.expect(close.0) {
                    open.pop();
                    continue;
                }
                if !self.expect(',') {
                    return Err(Stop::At("Expecting ',' delimiter", self.at));
                }
                self.space();
                if self.peek() == Some(close.0) {
                    return Err(Stop::Beyond(TRAILING_COMMA));
                }
                if close.0 == '}' {
                    self.member()?;
                }
                break;
            }
        }
    }

    /// An opening bracket: `true` for an empty container (complete), else the container is pushed and its first
    /// element is ready to read.
    fn open(&mut self, open: &mut Vec<Close>, close: char) -> Result<bool, Stop> {
        deeper(open.len())?;
        self.at += 1;
        self.space();
        if self.expect(close) {
            return Ok(true);
        }
        if close == '}' {
            self.member()?;
        }
        open.push(Close(close));
        Ok(false)
    }

    /// The key and the colon of an object member, ready for its value.
    fn member(&mut self) -> Result<(), Stop> {
        if self.peek() != Some('"') {
            return Err(Stop::At(
                "Expecting property name enclosed in double quotes",
                self.at,
            ));
        }
        let quote = self.at;
        self.at += 1;
        self.string(quote)?;
        self.space();
        if !self.expect(':') {
            return Err(Stop::At("Expecting ':' delimiter", self.at));
        }
        self.space();
        Ok(())
    }

    /// A constant or a number.
    fn scalar(&mut self, start: usize) -> Result<(), Stop> {
        for word in ["null", "true", "false", "NaN", "Infinity", "-Infinity"] {
            if self.starts_with(word) {
                self.at += word.chars().count();
                return Ok(());
            }
        }
        self.number(start)
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        self.at - start
    }

    /// `_match_number_unicode`: `-?(0|[1-9]\d*)(\.\d+)?([eE][-+]?\d+)?`; a literal that stops short leaves the rest
    /// for the caller to refuse.
    fn number(&mut self, start: usize) -> Result<(), Stop> {
        let none = Stop::At("Expecting value", start);
        self.expect('-');
        let whole = if self.expect('0') {
            1
        } else {
            match self.digits() {
                0 => return Err(none),
                count => count,
            }
        };
        let mut integer = true;
        let digit_at =
            |scan: &Self, ahead: usize| scan.chars.get(ahead).is_some_and(char::is_ascii_digit);
        if self.peek() == Some('.') && digit_at(self, self.at + 1) {
            self.at += 1;
            self.digits();
            integer = false;
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            let mut ahead = self.at + 1;
            if matches!(self.chars.get(ahead), Some('+' | '-')) {
                ahead += 1;
            }
            if digit_at(self, ahead) {
                self.at = ahead;
                self.digits();
                integer = false;
            }
        }
        if integer && whole > INT_DIGITS_LIMIT {
            return Err(Stop::Beyond("an integer of more than 4300 digits"));
        }
        Ok(())
    }

    /// `scanstring`: the string whose opening quote is at `quote`; `at` is after it.
    fn string(&mut self, quote: usize) -> Result<(), Stop> {
        loop {
            let Some(c) = self.peek() else {
                return Err(Stop::At("Unterminated string starting at", quote));
            };
            match c {
                '"' => {
                    self.at += 1;
                    return Ok(());
                }
                '\0'..='\x1f' => return Err(Stop::At("Invalid control character at", self.at)),
                '\\' => {
                    self.at += 1;
                    self.escape(quote)?;
                }
                _ => self.at += 1,
            }
        }
    }

    /// The escape after a backslash (`at` is after it).
    fn escape(&mut self, quote: usize) -> Result<(), Stop> {
        let Some(c) = self.peek() else {
            return Err(Stop::At("Unterminated string starting at", quote));
        };
        if c != 'u' {
            if matches!(c, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') {
                self.at += 1;
                return Ok(());
            }
            return Err(Stop::At("Invalid \\escape", self.at - 1));
        }
        let unit = self.at;
        let Some(first) = self.hex(unit + 1)? else {
            return Err(Stop::At("Invalid \\uXXXX escape", unit));
        };
        self.at = unit + 5;
        // a high surrogate takes the escape after it when six more characters follow
        let pair =
            self.chars.get(self.at) == Some(&'\\') && self.chars.get(self.at + 1) == Some(&'u');
        if (0xd800..0xdc00).contains(&first) && pair && self.at + 6 < self.chars.len() {
            let second = self.at + 1;
            if self.hex(second + 1)?.is_none() {
                return Err(Stop::At("Invalid \\uXXXX escape", second));
            }
            self.at += 6;
        }
        Ok(())
    }

    /// Four hex digits from `from`: `Ok(None)` where one is not a digit or the text ends before them. Good digits
    /// that end the text are worded differently by the Python versions, so that is not judged.
    fn hex(&self, from: usize) -> Result<Option<u32>, Stop> {
        let Some(digits) = self.chars.get(from..from + 4) else {
            return Ok(None);
        };
        let mut value = 0;
        for c in digits {
            let Some(digit) = c.to_digit(16) else {
                return Ok(None);
            };
            value = value * 16 + digit;
        }
        if from + 4 == self.chars.len() {
            return Err(Stop::Beyond(UNIT_AT_END));
        }
        Ok(Some(value))
    }
}

pub(super) const UNIT_AT_END: &str =
    "a \\u escape that ends the text, whose error the Python versions word differently";

pub(super) const TRAILING_COMMA: &str =
    "a comma before a closing bracket, worded by the Python version (3.13 and later name it)";

fn deeper(depth: usize) -> Result<usize, Stop> {
    if depth >= DEPTH_LIMIT {
        Err(Stop::Beyond(TOO_DEEP))
    } else {
        Ok(depth + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::{Check, check};

    /// Texts with what `json.loads` of `CPython` 3.15 raises on them (`None`: it reads them).
    const CASES: &[(&str, Option<&str>)] = &[
        ("", Some("Expecting value: line 1 column 1 (char 0)")),
        (" ", Some("Expecting value: line 1 column 2 (char 1)")),
        ("\n\n  ", Some("Expecting value: line 3 column 3 (char 4)")),
        ("[", Some("Expecting value: line 1 column 2 (char 1)")),
        (
            "{",
            Some("Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"),
        ),
        (
            "[1 2]",
            Some("Expecting ',' delimiter: line 1 column 4 (char 3)"),
        ),
        (
            "{1:2}",
            Some("Expecting property name enclosed in double quotes: line 1 column 2 (char 1)"),
        ),
        (
            "{\"a\" 1}",
            Some("Expecting ':' delimiter: line 1 column 6 (char 5)"),
        ),
        (
            "{\"a\":}",
            Some("Expecting value: line 1 column 6 (char 5)"),
        ),
        (
            "{\"a\":1",
            Some("Expecting ',' delimiter: line 1 column 7 (char 6)"),
        ),
        (
            "{\"a\":1 \"b\":2}",
            Some("Expecting ',' delimiter: line 1 column 8 (char 7)"),
        ),
        ("[1] x", Some("Extra data: line 1 column 5 (char 4)")),
        ("nul", Some("Expecting value: line 1 column 1 (char 0)")),
        ("tru", Some("Expecting value: line 1 column 1 (char 0)")),
        (
            "[01]",
            Some("Expecting ',' delimiter: line 1 column 3 (char 2)"),
        ),
        ("[-]", Some("Expecting value: line 1 column 2 (char 1)")),
        ("[-x]", Some("Expecting value: line 1 column 2 (char 1)")),
        (
            "[1.]",
            Some("Expecting ',' delimiter: line 1 column 3 (char 2)"),
        ),
        (
            "[1e]",
            Some("Expecting ',' delimiter: line 1 column 3 (char 2)"),
        ),
        ("[.5]", Some("Expecting value: line 1 column 2 (char 1)")),
        ("[+1]", Some("Expecting value: line 1 column 2 (char 1)")),
        (
            "[\"a",
            Some("Unterminated string starting at: line 1 column 2 (char 1)"),
        ),
        (
            "[\"a\nb\"]",
            Some("Invalid control character at: line 1 column 4 (char 3)"),
        ),
        (
            "[\"a\u{1}\"]",
            Some("Invalid control character at: line 1 column 4 (char 3)"),
        ),
        (
            "[\"\\x\"]",
            Some("Invalid \\escape: line 1 column 3 (char 2)"),
        ),
        (
            "[\"\\",
            Some("Unterminated string starting at: line 1 column 2 (char 1)"),
        ),
        (
            "[\"\\u12g\"]",
            Some("Invalid \\uXXXX escape: line 1 column 4 (char 3)"),
        ),
        (
            "[\"\\u12\"]",
            Some("Invalid \\uXXXX escape: line 1 column 4 (char 3)"),
        ),
        (
            "[\"\\ud800\\u12\"]",
            Some("Invalid \\uXXXX escape: line 1 column 10 (char 9)"),
        ),
        (
            "[\"\\ud800\\u12zz\"]",
            Some("Invalid \\uXXXX escape: line 1 column 10 (char 9)"),
        ),
        ("[\"\\ud800\\u1234\"]", None),
        ("[\"\\ud800\\ud800\"]", None),
        (
            "[\"\\ud800\\u\"]",
            Some("Invalid \\uXXXX escape: line 1 column 10 (char 9)"),
        ),
        ("['a']", Some("Expecting value: line 1 column 2 (char 1)")),
        (
            "[1,\n 2,\n x]",
            Some("Expecting value: line 3 column 2 (char 9)"),
        ),
        (
            "{\n \"a\": 1,\n \"b\" 2\n}",
            Some("Expecting ':' delimiter: line 3 column 6 (char 16)"),
        ),
        (
            "[\u{e9} 1]",
            Some("Expecting value: line 1 column 2 (char 1)"),
        ),
        (
            "[\"\u{e9}\", \u{e9}]",
            Some("Expecting value: line 1 column 7 (char 6)"),
        ),
        ("\"x\" y", Some("Extra data: line 1 column 5 (char 4)")),
        ("}", Some("Expecting value: line 1 column 1 (char 0)")),
        ("]", Some("Expecting value: line 1 column 1 (char 0)")),
        (
            "[[1], [2 3]]",
            Some("Expecting ',' delimiter: line 1 column 10 (char 9)"),
        ),
        (
            "{\"a\": [1, {\"b\": }]}",
            Some("Expecting value: line 1 column 17 (char 16)"),
        ),
        (
            "[1,2",
            Some("Expecting ',' delimiter: line 1 column 5 (char 4)"),
        ),
        ("[1,2,", Some("Expecting value: line 1 column 6 (char 5)")),
        (
            "{\"a\":1,",
            Some("Expecting property name enclosed in double quotes: line 1 column 8 (char 7)"),
        ),
        (
            "{\"a\"",
            Some("Expecting ':' delimiter: line 1 column 5 (char 4)"),
        ),
        ("{\"a\":", Some("Expecting value: line 1 column 6 (char 5)")),
        (
            "\u{feff}[]",
            Some("Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)"),
        ),
        ("Infinit", Some("Expecting value: line 1 column 1 (char 0)")),
        (
            "[-Infinity",
            Some("Expecting ',' delimiter: line 1 column 11 (char 10)"),
        ),
        ("NaN x", Some("Extra data: line 1 column 5 (char 4)")),
        (
            "[1e5 x]",
            Some("Expecting ',' delimiter: line 1 column 6 (char 5)"),
        ),
    ];

    #[test]
    fn the_error_is_the_one_python_raises() {
        for (text, error) in CASES {
            let want = error.map_or(Check::Valid, |e| Check::Refused(e.to_owned()));
            assert_eq!(check(text), want, "{text:?}");
        }
    }

    #[test]
    fn what_the_python_versions_word_differently_is_not_judged() {
        for text in [
            "[1,]",
            "{\"a\":1,}",
            "[\"\\u1234",
            "[\"\\ud800\\u1234",
            &format!("[{}]", "9".repeat(4301)),
            &("[".repeat(1001) + &"]".repeat(1001)),
        ] {
            assert!(matches!(check(text), Check::Beyond(_)), "{text:?}");
        }
        let long = format!("[{}]", "9".repeat(4300));
        assert_eq!(check(&long), Check::Valid);
    }

    #[test]
    fn what_serde_refuses_and_python_reads_is_valid() {
        for text in [
            "[NaN, Infinity, -Infinity]",
            "[1e999]",
            "{\"a\": 1, \"a\": 2}",
            "[\"\\ud800\"]",
        ] {
            assert_eq!(check(text), Check::Valid, "{text:?}");
        }
    }
}
