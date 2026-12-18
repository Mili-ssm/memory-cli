//! The value Python's `json.loads` builds, for the settle files and the verdicts: `None`, booleans, integers (held
//! to 128 bits), floats (`NaN` and the infinities too), texts, lists and dicts that keep the order of their keys
//! and, for a repeated key, the first place and the last value. Its `str` and `repr` are Python's.
//!
//! What Python reads and this model does not hold is [`Beyond`], named: an integer past 128 bits, a lone surrogate
//! (a Rust string cannot hold it) and nesting past [`syntax`]'s bound.

use super::dump::walk::Frame;
use super::dump::{Layout, write_pairs};
use super::syntax::{self, Check, TRAILING_COMMA, UNIT_AT_END};
use std::fmt::Write as _;

use super::Mode;
use crate::py::repr::{repr, repr_float};

/// A text Python reads and this model cannot hold; the reason says which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beyond(pub &'static str);

const BIG_INT: Beyond = Beyond("an integer past 128 bits");
/// The most digits a wide read holds: Python refuses more than `sys.get_int_max_str_digits()`, never set below 640.
const WIDE_DIGITS: usize = 640;
const SURROGATE: Beyond = Beyond("a lone surrogate escape");

/// A JSON value as Python holds it.
#[derive(Debug, Clone, PartialEq)]
pub enum PyValue {
    Null,
    Bool(bool),
    Int(i128),
    /// An integer past 128 bits, as the decimal text Python prints: read by [`parse_value_wide`] and carried into the
    /// project settings JSON text; every narrow reader still defers on it.
    Big(String),
    Float(f64),
    Str(String),
    /// A text that holds a lone surrogate (Python's `str` does, a Rust string cannot), as its code points; only
    /// [`parse_value_state`] makes one, and it is a value, never a dict key.
    LoneStr(Vec<u32>),
    List(Vec<PyValue>),
    Dict(Vec<(String, PyValue)>),
}

/// `json.loads(text)`; `Ok(None)` when Python raises `ValueError` for the text (the callers that skip a bad line).
///
/// # Errors
/// [`Beyond`] for a text Python may read and this model cannot hold, or whose refusal depends on a setting.
pub fn parse_value(text: &str) -> Result<Option<PyValue>, Beyond> {
    parse(text, Hold::Narrow)
}

/// [`parse_value`] for a file this port rewrites whole (the registry): an integer past 128 bits (up to 640 digits,
/// below every limit `PYTHONINTMAXSTRDIGITS` can set) is held as [`PyValue::Big`], so it is written back as read.
///
/// # Errors
/// [`Beyond`] as [`parse_value`], and for an integer of more than 640 digits.
pub fn parse_value_wide(text: &str) -> Result<Option<PyValue>, Beyond> {
    parse(text, Hold::Big)
}

/// [`parse_value_wide`] for the settle state, which also holds a lone surrogate in a text value as
/// [`PyValue::LoneStr`] (in a dict key it stays [`Beyond`]).
///
/// # Errors
/// [`Beyond`] as [`parse_value_wide`], and for a lone surrogate in a key.
pub fn parse_value_state(text: &str) -> Result<Option<PyValue>, Beyond> {
    parse(text, Hold::BigAndLone)
}

/// What a read holds beyond the narrow model.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hold {
    Narrow,
    Big,
    BigAndLone,
}

fn parse(text: &str, hold: Hold) -> Result<Option<PyValue>, Beyond> {
    match syntax::check(text) {
        Check::Valid => build_with(text, hold).map(Some),
        Check::Refused(_) => Ok(None),
        // a grammar error whose words the Python versions differ on is an error for all of them
        Check::Beyond(why) if why == TRAILING_COMMA || why == UNIT_AT_END => Ok(None),
        Check::Beyond(why) => Err(Beyond(why)),
    }
}

/// The value of a text [`syntax::check`] found [`Check::Valid`].
///
/// # Errors
/// [`Beyond`] for what the model does not hold.
pub fn build(text: &str) -> Result<PyValue, Beyond> {
    build_with(text, Hold::Narrow)
}

fn build_with(text: &str, hold: Hold) -> Result<PyValue, Beyond> {
    let mut read = Read {
        chars: text.chars().collect(),
        at: 0,
        hold,
    };
    read.space();
    read.value()
}

struct Read {
    chars: Vec<char>,
    at: usize,
    hold: Hold,
}

/// A text as read: whole, or with a lone surrogate (its code points).
enum Text {
    Plain(String),
    Lone(Vec<u32>),
}

/// A container the reader has opened and not yet closed; a dict holds the key of its pending value.
enum Open {
    List(Vec<PyValue>),
    Dict(Vec<(String, PyValue)>, String),
}

/// How a value starts.
enum Start {
    Value(PyValue),
    Open(Open),
}

/// What an escape reads.
enum Escaped {
    Char(char),
    Lone(u32),
}

impl Read {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.at += 1;
        }
    }

    fn word(&mut self, word: &str) -> bool {
        let found = word
            .chars()
            .enumerate()
            .all(|(offset, c)| self.chars.get(self.at + offset) == Some(&c));
        if found {
            self.at += word.chars().count();
        }
        found
    }

    /// A value and everything under it, read with a stack of open containers on the heap: the depth of a text costs
    /// no stack, whatever the size of a frame in a build.
    fn value(&mut self) -> Result<PyValue, Beyond> {
        let mut open: Vec<Open> = Vec::new();
        loop {
            let mut done = match self.start()? {
                Start::Value(value) => value,
                Start::Open(container) => {
                    open.push(container);
                    continue;
                }
            };
            // the value is complete: it goes into its container, and a container the text closes is complete too
            loop {
                let Some(container) = open.last_mut() else {
                    return Ok(done);
                };
                match container {
                    Open::List(items) => items.push(done),
                    Open::Dict(pairs, key) => insert(pairs, std::mem::take(key), done),
                }
                self.space();
                let more = self.peek() == Some(',');
                self.at += 1;
                if more {
                    self.space();
                    if let Some(Open::Dict(_, key)) = open.last_mut() {
                        *key = self.key()?;
                    }
                    break;
                }
                done = match open.pop() {
                    Some(Open::List(items)) => PyValue::List(items),
                    Some(Open::Dict(pairs, _)) => PyValue::Dict(pairs),
                    // the pending container was found above: never reached
                    None => return Err(Beyond("an unbalanced container")),
                };
            }
        }
    }

    /// The start of a value: a scalar or an empty container whole, or a container with its first key read.
    fn start(&mut self) -> Result<Start, Beyond> {
        match self.peek() {
            Some('"') => Ok(Start::Value(match self.string()? {
                Text::Plain(text) => PyValue::Str(text),
                Text::Lone(points) => PyValue::LoneStr(points),
            })),
            Some(mark @ ('[' | '{')) => {
                self.at += 1;
                self.space();
                let (close, empty, container) = if mark == '[' {
                    (']', PyValue::List(Vec::new()), Open::List(Vec::new()))
                } else {
                    (
                        '}',
                        PyValue::Dict(Vec::new()),
                        Open::Dict(Vec::new(), String::new()),
                    )
                };
                if self.peek() == Some(close) {
                    self.at += 1;
                    return Ok(Start::Value(empty));
                }
                Ok(Start::Open(match container {
                    Open::Dict(pairs, _) => Open::Dict(pairs, self.key()?),
                    list @ Open::List(_) => list,
                }))
            }
            _ => match self.constant() {
                Some(value) => Ok(Start::Value(value)),
                None => self.number().map(Start::Value),
            },
        }
    }

    /// `null`, `true`, `false`, `NaN` and the infinities.
    fn constant(&mut self) -> Option<PyValue> {
        for (word, value) in [
            ("null", PyValue::Null),
            ("true", PyValue::Bool(true)),
            ("false", PyValue::Bool(false)),
            ("NaN", PyValue::Float(f64::NAN)),
            ("Infinity", PyValue::Float(f64::INFINITY)),
            ("-Infinity", PyValue::Float(f64::NEG_INFINITY)),
        ] {
            if self.word(word) {
                return Some(value);
            }
        }
        None
    }

    /// The number the grammar already checked: an integer when it has no fraction or exponent.
    fn number(&mut self) -> Result<PyValue, Beyond> {
        let start = self.at;
        while matches!(self.peek(), Some('0'..='9' | '.' | 'e' | 'E' | '+' | '-')) {
            self.at += 1;
        }
        let token: String = self.chars[start..self.at].iter().collect();
        if token.contains(['.', 'e', 'E']) {
            Ok(PyValue::Float(token.parse().expect("a checked number")))
        } else {
            match token.parse() {
                Ok(n) => Ok(PyValue::Int(n)),
                Err(_)
                    if self.hold != Hold::Narrow
                        && token.trim_start_matches('-').len() <= WIDE_DIGITS =>
                {
                    Ok(PyValue::Big(token))
                }
                Err(_) => Err(BIG_INT),
            }
        }
    }

    fn string(&mut self) -> Result<Text, Beyond> {
        self.at += 1;
        let mut out = String::new();
        let mut lone: Option<Vec<u32>> = None;
        loop {
            let c = self.peek().expect("a checked string ends");
            self.at += 1;
            let point = match c {
                '"' => {
                    return Ok(match lone {
                        Some(points) => Text::Lone(points),
                        None => Text::Plain(out),
                    });
                }
                '\\' => match self.escape()? {
                    Escaped::Char(c) => c,
                    Escaped::Lone(unit) => {
                        let held = lone.get_or_insert_with(|| out.chars().map(u32::from).collect());
                        held.push(unit);
                        continue;
                    }
                },
                c => c,
            };
            match &mut lone {
                Some(held) => held.push(u32::from(point)),
                None => out.push(point),
            }
        }
    }

    fn unit(&mut self) -> u32 {
        let digits: String = self.chars[self.at..self.at + 4].iter().collect();
        self.at += 4;
        u32::from_str_radix(&digits, 16).expect("a checked escape")
    }

    fn escape(&mut self) -> Result<Escaped, Beyond> {
        let c = self.peek().expect("a checked escape");
        self.at += 1;
        Ok(Escaped::Char(match c {
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => return self.code_point(),
            plain => plain,
        }))
    }

    /// `\uXXXX`, a high surrogate joined with the low one that follows it.
    fn code_point(&mut self) -> Result<Escaped, Beyond> {
        let first = self.unit();
        let mut point = first;
        if (0xd800..0xdc00).contains(&first)
            && self.chars.get(self.at) == Some(&'\\')
            && self.chars.get(self.at + 1) == Some(&'u')
        {
            let saved = self.at;
            self.at += 2;
            let second = self.unit();
            if (0xdc00..0xe000).contains(&second) {
                point = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
            } else {
                self.at = saved;
            }
        }
        match char::from_u32(point) {
            Some(c) => Ok(Escaped::Char(c)),
            None if self.hold == Hold::BigAndLone => Ok(Escaped::Lone(point)),
            None => Err(SURROGATE),
        }
    }

    /// A key and the colon after it, ready for the value.
    fn key(&mut self) -> Result<String, Beyond> {
        let Text::Plain(key) = self.string()? else {
            return Err(SURROGATE);
        };
        self.space();
        self.at += 1; // the colon
        self.space();
        Ok(key)
    }
}

/// A repeated key keeps its first place and takes the last value.
fn insert(pairs: &mut Vec<(String, PyValue)>, key: String, value: PyValue) {
    match pairs.iter_mut().find(|(name, _)| *name == key) {
        Some(slot) => slot.1 = value,
        None => pairs.push((key, value)),
    }
}

impl PyValue {
    /// `value.get(key)` of a dict; `None` for a key it lacks and for anything that is not a dict.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&PyValue> {
        match self {
            PyValue::Dict(pairs) => pairs.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The code points of a `str`, a lone surrogate among them (`None` for any other value).
    #[must_use]
    pub fn code_points(&self) -> Option<Vec<u32>> {
        match self {
            PyValue::Str(text) => Some(
                text.chars()
                    .map(|c| super::surrogate_of(c).unwrap_or_else(|| u32::from(c)))
                    .collect(),
            ),
            PyValue::LoneStr(points) => Some(points.clone()),
            _ => None,
        }
    }

    /// The `str` of these code points: a [`PyValue::LoneStr`] when one is a lone surrogate.
    #[must_use]
    pub fn from_code_points(points: Vec<u32>) -> PyValue {
        match points.iter().map(|&p| char::from_u32(p)).collect() {
            Some(text) => PyValue::Str(text),
            None => PyValue::LoneStr(points),
        }
    }

    /// The text of a `str` as the loaders of file names hold it: a [`PyValue::LoneStr`] whose lone surrogates all
    /// are U+DC80..=U+DCFF (invalid bytes) is the text with their stand-ins ([`super::ESCAPE_BASE`]), so it equals
    /// the handle of that file. `None` for anything else (another lone surrogate names no file).
    #[must_use]
    pub fn handle_text(&self) -> Option<String> {
        match self {
            PyValue::Str(text) => Some(text.clone()),
            PyValue::LoneStr(points) => points
                .iter()
                .map(|&p| match p {
                    0xdc80..=0xdcff => char::from_u32(super::ESCAPE_BASE + (p - 0xdc00)),
                    p => char::from_u32(p),
                })
                .collect(),
            _ => None,
        }
    }

    /// The text of a `str`.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            PyValue::Str(text) => Some(text),
            _ => None,
        }
    }

    /// `isinstance(value, int)` and its value (a boolean is `0` or `1`).
    #[must_use]
    pub fn as_int(&self) -> Option<i128> {
        match self {
            PyValue::Bool(b) => Some(i128::from(*b)),
            PyValue::Int(n) => Some(*n),
            _ => None,
        }
    }

    /// `bool(value)`.
    #[must_use]
    pub fn truthy(&self) -> bool {
        match self {
            PyValue::Null => false,
            PyValue::Bool(b) => *b,
            PyValue::Int(n) => *n != 0,
            PyValue::Big(_) | PyValue::LoneStr(_) => true,
            PyValue::Float(f) => *f != 0.0,
            PyValue::Str(s) => !s.is_empty(),
            PyValue::List(items) => !items.is_empty(),
            PyValue::Dict(pairs) => !pairs.is_empty(),
        }
    }

    /// `json.dumps(value)` with the default separators and `allow_nan`: keys and texts escaped as `mode` says,
    /// floats as `float.__repr__` prints them (`NaN` and the infinities as words), a repeated key never appears
    /// (the model holds one).
    #[must_use]
    pub fn dumps(&self, mode: Mode) -> String {
        super::dump::dumps_with(self, mode, Layout::default())
    }

    /// [`PyValue::dumps`] of a dict held as its pairs, without building the value.
    #[must_use]
    pub fn dumps_pairs(pairs: &[(String, PyValue)], mode: Mode) -> String {
        let mut out = String::new();
        write_pairs(&mut out, pairs, mode);
        out
    }

    /// `repr(value)`.
    #[must_use]
    pub fn repr(&self) -> String {
        let mut out = String::new();
        let mut stack: Vec<Frame<'_>> = open_repr(&mut out, self).into_iter().collect();
        while let Some(frame) = stack.last_mut() {
            let Some(step) = frame.next_step() else {
                out.push(frame.close());
                stack.pop();
                continue;
            };
            if !step.first {
                out.push_str(", ");
            }
            if let Some(key) = step.key {
                out.push_str(&repr(key));
                out.push_str(": ");
            }
            if let Some(child) = open_repr(&mut out, step.value) {
                stack.push(child);
            }
        }
        out
    }

    /// `str(value)`: a text as it is, anything else as `repr` writes it.
    #[must_use]
    pub fn to_text(&self) -> String {
        match self {
            PyValue::Null => "None".to_owned(),
            PyValue::Bool(true) => "True".to_owned(),
            PyValue::Bool(false) => "False".to_owned(),
            PyValue::Int(n) => n.to_string(),
            PyValue::Big(digits) => digits.clone(),
            PyValue::Float(f) => repr_float(*f),
            PyValue::Str(text) => text.clone(),
            PyValue::LoneStr(points) => lone_text(points),
            container => container.repr(),
        }
    }
}

/// A scalar or an empty container whole, a non-empty one as its opening mark with its [`Frame`].
fn open_repr<'a>(out: &mut String, value: &'a PyValue) -> Option<Frame<'a>> {
    match value {
        PyValue::Str(text) => out.push_str(&repr(text)),
        PyValue::List(items) if !items.is_empty() => {
            out.push('[');
            return Some(Frame::list(items));
        }
        PyValue::Dict(pairs) if !pairs.is_empty() => {
            out.push('{');
            return Some(Frame::pairs(pairs));
        }
        PyValue::List(_) => out.push_str("[]"),
        PyValue::Dict(_) => out.push_str("{}"),
        other => out.push_str(&other.to_text()),
    }
    None
}

/// A text with a lone surrogate as `\uXXXX`: Python cannot print one either, so this is only for diagnostics.
fn lone_text(points: &[u32]) -> String {
    let mut out = String::new();
    for &point in points {
        match char::from_u32(point) {
            Some(c) => out.push(c),
            None => {
                let _ = write!(out, "\\u{point:04x}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Beyond, Layout, Mode, PyValue, parse_value, parse_value_state, parse_value_wide};
    use crate::py::json::dump::dumps_with;

    fn read(text: &str) -> PyValue {
        parse_value(text).expect("held").expect("read")
    }

    #[test]
    fn numbers_are_read_as_python_reads_them() {
        assert_eq!(read("-0"), PyValue::Int(0));
        assert_eq!(read("18446744073709551615"), PyValue::Int(u64::MAX.into()));
        assert_eq!(read("1e999"), PyValue::Float(f64::INFINITY));
        assert_eq!(read("-1E999"), PyValue::Float(f64::NEG_INFINITY));
        assert_eq!(read("1.0"), PyValue::Float(1.0));
        assert!(matches!(read("NaN"), PyValue::Float(f) if f.is_nan()));
        assert_eq!(read("-Infinity"), PyValue::Float(f64::NEG_INFINITY));
        assert_eq!(read("[true, false, null]").to_text(), "[True, False, None]");
    }

    #[test]
    fn a_repeated_key_keeps_its_place_and_takes_the_last_value() {
        let value = read(r#"{"a": 1, "b": 2, "a": 3}"#);
        assert_eq!(value.to_text(), "{'a': 3, 'b': 2}");
    }

    #[test]
    fn strings_hold_their_escapes_and_pairs() {
        assert_eq!(
            read(r#""aé😀\n\/""#),
            PyValue::Str("a\u{e9}\u{1f600}\n/".into())
        );
    }

    #[test]
    fn what_python_holds_and_this_model_does_not_is_named() {
        let past = parse_value(&"9".repeat(40));
        assert_eq!(past, Err(Beyond("an integer past 128 bits")));
        for text in [r#""\ud800""#, r#""\udc00""#, r#""\ud800A""#] {
            assert_eq!(
                parse_value(text),
                Err(Beyond("a lone surrogate escape")),
                "{text}"
            );
        }
        assert!(parse_value(&("[".repeat(1100) + &"]".repeat(1100))).is_err());
        assert_eq!(parse_value("{"), Ok(None));
        assert_eq!(parse_value("[1,]"), Ok(None));
    }

    #[test]
    fn a_wide_read_holds_a_big_integer_as_its_digits() {
        let big = "9".repeat(40);
        let value = parse_value_wide(&format!("[{big}, -{big}]"))
            .unwrap()
            .unwrap();
        assert_eq!(value.dumps(Mode::Utf8), format!("[{big}, -{big}]"));
        assert!(
            value.truthy()
                && matches!(&value, PyValue::List(items) if items[0] == PyValue::Big(big))
        );
        let past = parse_value_wide(&"9".repeat(641));
        assert_eq!(past, Err(Beyond("an integer past 128 bits")));
    }

    fn state_dumps(text: &str) -> String {
        parse_value_state(text)
            .expect("held")
            .expect("read")
            .dumps(Mode::AsciiSurrogateEscape)
    }

    #[test]
    fn a_state_read_keeps_a_lone_surrogate_and_writes_it_back_as_python_does() {
        for text in [
            r#"["\ud800"]"#,
            r#"["\udc80"]"#,
            r#"["\udfff", "a\udc80b\ud83d\ude00"]"#,
            // a real pair (U+10F000, U+10F480) is no lone surrogate: written as the pair it is
            r#"["\udbfc\udc00", "\udbfd\udc80"]"#,
            r#"["\ud800", "\udbfc\udc00"]"#,
        ] {
            assert_eq!(state_dumps(text), text);
        }
        // narrow and wide reads still refuse one
        assert!(parse_value(r#"["\ud800"]"#).is_err());
        assert!(parse_value_wide(r#"["\ud800"]"#).is_err());
        // a key holds none
        assert!(parse_value_state(r#"{"\ud800": 1}"#).is_err());
    }

    #[test]
    fn a_real_character_of_the_old_stand_in_ranges_is_no_lone_surrogate() {
        let text = "[\"\u{10f000}\", \"\u{10f480}\"]";
        let value = parse_value_state(text).expect("held").expect("read");
        assert!(
            matches!(&value, PyValue::List(items) if items.iter().all(|i| i.as_text().is_some()))
        );
        assert_eq!(
            value.dumps(Mode::AsciiSurrogateEscape),
            r#"["\udbfc\udc00", "\udbfd\udc80"]"#
        );
    }

    #[test]
    fn a_lone_text_of_invalid_bytes_is_the_handle_of_their_file() {
        let read = |text: &str| parse_value_state(text).unwrap().unwrap();
        let PyValue::List(items) = read(r#"["a\udc80", "\udcff", "\ud800", "plain"]"#) else {
            panic!("a list")
        };
        let handles: Vec<_> = items.iter().map(PyValue::handle_text).collect();
        assert_eq!(
            handles,
            [
                Some("a\u{10ff80}".to_owned()),
                Some("\u{10ffff}".to_owned()),
                None,
                Some("plain".to_owned())
            ]
        );
    }

    #[test]
    fn lone_texts_order_by_code_point() {
        let value = parse_value_state(r#"["\ud800", "a", "\udc80", "\udbfc\udc00"]"#)
            .expect("held")
            .expect("read");
        let PyValue::List(items) = value else {
            panic!("a list")
        };
        let mut points: Vec<_> = items.iter().filter_map(PyValue::code_points).collect();
        points.sort();
        assert_eq!(
            points,
            [vec![0x61], vec![0xd800], vec![0xdc80], vec![0x10_f000]]
        );
    }

    /// Debug frames are larger on Windows (1 MiB main thread) than on Linux: the reader and the writers keep their
    /// nesting on the heap, so a text at the bound is read, written and printed on a quarter of that. Dropping the
    /// value is the type's own recursion (about 250 KiB in a Linux debug build), so it drops on the test thread.
    #[test]
    fn a_text_at_the_bound_is_handled_on_a_quarter_mebibyte_stack() {
        const BOUND: usize = 1000;
        let lists = "[".repeat(BOUND) + "1" + &"]".repeat(BOUND);
        let dicts = "{\"k\": ".repeat(BOUND) + "1" + &"}".repeat(BOUND);
        for text in [lists, dicts] {
            let value = std::thread::Builder::new()
                .stack_size(256 << 10)
                .spawn(move || {
                    let value = parse_value_wide(&text).expect("held").expect("read");
                    assert!(value.dumps(Mode::Ascii).len() >= BOUND);
                    for layout in [
                        Layout::indented(2),
                        Layout::indented(2).sorted(),
                        Layout::default().compact(),
                    ] {
                        assert!(dumps_with(&value, Mode::Ascii, layout).len() >= BOUND);
                    }
                    assert!(value.to_text().len() >= BOUND);
                    value
                })
                .expect("a thread")
                .join()
                .expect("the readers and writers fit the stack");
            drop(value);
        }
        assert!(parse_value_wide(&("[".repeat(BOUND + 1) + &"]".repeat(BOUND + 1))).is_err());
    }

    #[test]
    fn values_print_as_str_and_repr_do() {
        let value = read(r#"[1.5, 1e16, 1e-5, 100000.0, "it's", {"k": [null]}]"#);
        assert_eq!(
            value.to_text(),
            "[1.5, 1e+16, 1e-05, 100000.0, \"it's\", {'k': [None]}]"
        );
        assert!(PyValue::Float(f64::NAN).truthy());
        assert!(!PyValue::Float(-0.0).truthy());
    }

    #[test]
    fn dumps_writes_what_python_json_dumps_writes() {
        let text = r#"{"a": [true, false, null, -0, 1e2, -0.0, NaN, -Infinity, 1e400, 18446744073709551615, 0.1, "é\u0001"], "a": 1, "b": {}}"#;
        assert_eq!(
            read(text).dumps(Mode::Ascii),
            r#"{"a": 1, "b": {}}"#,
            "the last value of a repeated key"
        );
        let text = text.replace(r#""a": 1, "#, "");
        assert_eq!(
            read(&text).dumps(Mode::Ascii),
            r#"{"a": [true, false, null, 0, 100.0, -0.0, NaN, -Infinity, Infinity, 18446744073709551615, 0.1, "\u00e9\u0001"], "b": {}}"#
        );
    }

    #[test]
    fn a_stand_in_of_an_invalid_byte_dumps_as_one_lone_surrogate() {
        let value = PyValue::Dict(vec![(
            "\u{10ffe9}".into(),
            PyValue::Str("\u{10ffe9}".into()),
        )]);
        assert_eq!(
            value.dumps(Mode::AsciiSurrogateEscape),
            r#"{"\udce9": "\udce9"}"#
        );
    }
}
