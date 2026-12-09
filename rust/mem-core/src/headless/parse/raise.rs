//! What Python's `parse` raises on a line the `claude` CLI never writes, with the exception's class and text, and
//! the dict keys Python compares (`1 == 1.0 == True`, `hash` refuses a list or dict).

use serde_json::Value;
use std::fmt;

/// An exception `parse` raises in Python: `class` is its type name, `message` its `str()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonError {
    pub class: &'static str,
    pub message: String,
}

impl fmt::Display for PythonError {
    /// The last line of a traceback: `AttributeError: 'list' object has no attribute 'get'`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.class, self.message)
    }
}

/// Why `parse` has no facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Python raises this exception here.
    Raises(PythonError),
    /// Python reads a line that this port cannot represent (a lone surrogate escape, nesting past serde's limit, a
    /// non-finite number anywhere but a result's cost, a cost string with non-ASCII digits): the outcome of the
    /// Python run is unknown, so the caller reports an unsupported session.
    OnlyPython,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Raises(error) => error.fmt(f),
            Self::OnlyPython => f.write_str("a session line only Python reads"),
        }
    }
}

pub(super) fn raises(class: &'static str, message: String) -> ParseError {
    ParseError::Raises(PythonError { class, message })
}

/// `type(value).__name__`.
pub(super) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) if number.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// `value.get` on a value that is not a dict.
pub(super) fn no_get(value: &Value) -> ParseError {
    raises(
        "AttributeError",
        format!("'{}' object has no attribute 'get'", type_name(value)),
    )
}

/// The integer a whole float equals (`1.0 == 1` in Python).
#[expect(
    clippy::cast_possible_truncation,
    reason = "a whole float below 1e18 is exact as an i128"
)]
fn integral(float: f64) -> Option<i128> {
    (float.fract() == 0.0 && float.abs() < 1e18).then_some(float as i128)
}

/// A dict key as Python compares it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Null,
    Int(i128),
    Float(u64),
    Str(String),
}

impl Key {
    /// `hash(value)` as a dict key: a list or dict raises `TypeError`, worded as Python 3.15 does
    /// (older versions print only the `unhashable type` part).
    pub(super) fn of(value: &Value) -> Result<Self, ParseError> {
        Ok(match value {
            Value::Null => Self::Null,
            Value::Bool(flag) => Self::Int(i128::from(*flag)),
            Value::Number(number) => number
                .as_i64()
                .map(i128::from)
                .or_else(|| number.as_u64().map(i128::from))
                .or_else(|| integral(number.as_f64()?))
                .map_or_else(
                    || Self::Float(number.as_f64().unwrap_or_default().to_bits()),
                    Self::Int,
                ),
            Value::String(text) => Self::Str(text.clone()),
            Value::Array(_) | Value::Object(_) => {
                return Err(raises(
                    "TypeError",
                    format!(
                        "cannot use '{0}' as a dict key (unhashable type: '{0}')",
                        type_name(value)
                    ),
                ));
            }
        })
    }
}
