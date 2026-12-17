//! The value Python's `json.loads` builds, for the settle files and the verdicts: `None`, booleans, integers (held
//! to 128 bits), floats (`NaN` and the infinities too), texts, lists and dicts that keep the order of their keys
//! and, for a repeated key, the first place and the last value. Its `str` and `repr` are Python's.
//!
//! What Python reads and this model does not hold is [`Beyond`], named: an integer past 128 bits, a lone surrogate
//! (a Rust string cannot hold it) and nesting past [`syntax`]'s bound.

use super::syntax::{self, Check, TRAILING_COMMA, UNIT_AT_END};
use super::{Mode, write_string};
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
    List(Vec<PyValue>),
    Dict(Vec<(String, PyValue)>),
}

/// `json.loads(text)`; `Ok(None)` when Python raises `ValueError` for the text (the callers that skip a bad line).
///
/// # Errors
/// [`Beyond`] for a text Python may read and this model cannot hold, or whose refusal depends on a setting.
pub fn parse_value(text: &str) -> Result<Option<PyValue>, Beyond> {
    parse(text, false)
}

/// [`parse_value`] for a file this port rewrites whole (the registry): an integer past 128 bits (up to 640 digits,
/// below every limit `PYTHONINTMAXSTRDIGITS` can set) is held as [`PyValue::Big`], so it is written back as read.
///
/// # Errors
/// [`Beyond`] as [`parse_value`], and for an integer of more than 640 digits.
pub fn parse_value_wide(text: &str) -> Result<Option<PyValue>, Beyond> {
    parse(text, true)
}

fn parse(text: &str, wide: bool) -> Result<Option<PyValue>, Beyond> {
    match syntax::check(text) {
        Check::Valid => build_with(text, wide).map(Some),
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
    build_with(text, false)
}

fn build_with(text: &str, wide: bool) -> Result<PyValue, Beyond> {
    let mut read = Read {
        chars: text.chars().collect(),
        at: 0,
        wide,
    };
    read.space();
    read.value()
}

struct Read {
    chars: Vec<char>,
    at: usize,
    wide: bool,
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

    fn value(&mut self) -> Result<PyValue, Beyond> {
        match self.peek() {
            Some('"') => return self.string().map(PyValue::Str),
            Some('[') => return self.list(),
            Some('{') => return self.dict(),
            _ => {}
        }
        for (word, value) in [
            ("null", PyValue::Null),
            ("true", PyValue::Bool(true)),
            ("false", PyValue::Bool(false)),
            ("NaN", PyValue::Float(f64::NAN)),
            ("Infinity", PyValue::Float(f64::INFINITY)),
            ("-Infinity", PyValue::Float(f64::NEG_INFINITY)),
        ] {
            if self.word(word) {
                return Ok(value);
            }
        }
        self.number()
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
                Err(_) if self.wide && token.trim_start_matches('-').len() <= WIDE_DIGITS => {
                    Ok(PyValue::Big(token))
                }
                Err(_) => Err(BIG_INT),
            }
        }
    }

    fn string(&mut self) -> Result<String, Beyond> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let c = self.peek().expect("a checked string ends");
            self.at += 1;
            match c {
                '"' => return Ok(out),
                '\\' => out.push(self.escape()?),
                c => out.push(c),
            }
        }
    }

    fn unit(&mut self) -> u32 {
        let digits: String = self.chars[self.at..self.at + 4].iter().collect();
        self.at += 4;
        u32::from_str_radix(&digits, 16).expect("a checked escape")
    }

    fn escape(&mut self) -> Result<char, Beyond> {
        let c = self.peek().expect("a checked escape");
        self.at += 1;
        Ok(match c {
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => return self.code_point(),
            plain => plain,
        })
    }

    /// `\uXXXX`, a high surrogate joined with the low one that follows it.
    fn code_point(&mut self) -> Result<char, Beyond> {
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
        char::from_u32(point).ok_or(SURROGATE)
    }

    fn list(&mut self) -> Result<PyValue, Beyond> {
        self.at += 1;
        let mut items = Vec::new();
        self.space();
        if self.peek() == Some(']') {
            self.at += 1;
            return Ok(PyValue::List(items));
        }
        loop {
            items.push(self.value()?);
            self.space();
            let more = self.peek() == Some(',');
            self.at += 1;
            if !more {
                return Ok(PyValue::List(items));
            }
            self.space();
        }
    }

    fn dict(&mut self) -> Result<PyValue, Beyond> {
        self.at += 1;
        let mut pairs: Vec<(String, PyValue)> = Vec::new();
        self.space();
        if self.peek() == Some('}') {
            self.at += 1;
            return Ok(PyValue::Dict(pairs));
        }
        loop {
            let key = self.string()?;
            self.space();
            self.at += 1; // the colon
            self.space();
            let value = self.value()?;
            match pairs.iter_mut().find(|(name, _)| *name == key) {
                Some(slot) => slot.1 = value,
                None => pairs.push((key, value)),
            }
            self.space();
            let more = self.peek() == Some(',');
            self.at += 1;
            if !more {
                return Ok(PyValue::Dict(pairs));
            }
            self.space();
        }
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
            PyValue::Big(_) => true,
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
        let mut out = String::new();
        self.write(&mut out, mode);
        out
    }

    fn write(&self, out: &mut String, mode: Mode) {
        match self {
            PyValue::Null => out.push_str("null"),
            PyValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            PyValue::Int(n) => out.push_str(&n.to_string()),
            PyValue::Big(digits) => out.push_str(digits),
            PyValue::Float(f) if f.is_nan() => out.push_str("NaN"),
            PyValue::Float(f) if f.is_infinite() => {
                out.push_str(if *f < 0.0 { "-Infinity" } else { "Infinity" });
            }
            PyValue::Float(f) => out.push_str(&repr_float(*f)),
            PyValue::Str(text) => write_string(out, text, mode),
            PyValue::List(items) => {
                out.push('[');
                for (at, item) in items.iter().enumerate() {
                    if at > 0 {
                        out.push_str(", ");
                    }
                    item.write(out, mode);
                }
                out.push(']');
            }
            PyValue::Dict(pairs) => {
                out.push('{');
                for (at, (key, item)) in pairs.iter().enumerate() {
                    if at > 0 {
                        out.push_str(", ");
                    }
                    write_string(out, key, mode);
                    out.push_str(": ");
                    item.write(out, mode);
                }
                out.push('}');
            }
        }
    }

    /// `repr(value)`.
    #[must_use]
    pub fn repr(&self) -> String {
        match self {
            PyValue::Str(text) => repr(text),
            PyValue::List(items) => {
                let shown: Vec<String> = items.iter().map(PyValue::repr).collect();
                format!("[{}]", shown.join(", "))
            }
            PyValue::Dict(pairs) => {
                let shown: Vec<String> = pairs
                    .iter()
                    .map(|(key, value)| format!("{}: {}", repr(key), value.repr()))
                    .collect();
                format!("{{{}}}", shown.join(", "))
            }
            other => other.to_text(),
        }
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
            container => container.repr(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Beyond, Mode, PyValue, parse_value, parse_value_wide};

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
        assert!(parse_value(&("[".repeat(600) + &"]".repeat(600))).is_err());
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
