//! `repr`, `str` and truthiness of a loaded [`Value`], as Python prints and tests them (error texts quote them):
//! `bool(value)`, `repr(value)` and `str(value)` on what PyYAML's `safe_load` returns (dict, list, str, int, float, bool, None).

use super::Value;
use crate::py::is_zero_int;
use crate::py::repr::{repr_float, repr_str};
use std::fmt::Write;

/// Python truthiness of a loaded value.
#[must_use]
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Int(digits) => !is_zero_int(digits),
        Value::Float(f) => *f != 0.0,
        Value::Str(s) => !s.is_empty(),
        Value::Date(_) | Value::DateTime { .. } => true,
        Value::List(items) => !items.is_empty(),
        Value::Map(pairs) => !pairs.is_empty(),
    }
}

/// The fields of `YYYY-MM-DDTHH:MM:SS[.ffffff]` (a date alone reads with a zero clock).
struct Clock {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    micro: u32,
}

impl Clock {
    fn of(text: &str) -> Self {
        let number = |range: std::ops::Range<usize>| {
            text.get(range).and_then(|t| t.parse().ok()).unwrap_or(0)
        };
        Self {
            year: i32::try_from(number(0..4)).unwrap_or(0),
            month: number(5..7),
            day: number(8..10),
            hour: number(11..13),
            minute: number(14..16),
            second: number(17..19),
            micro: text.get(20..).map_or(0, |m| m.parse().unwrap_or(0)),
        }
    }
}

fn repr_datetime(out: &mut String, text: &str, offset: Option<i64>) {
    let at = Clock::of(text);
    let _ = write!(
        out,
        "datetime.datetime({}, {}, {}, {}, {}",
        at.year, at.month, at.day, at.hour, at.minute
    );
    if at.second != 0 || at.micro != 0 {
        let _ = write!(out, ", {}", at.second);
    }
    if at.micro != 0 {
        let _ = write!(out, ", {}", at.micro);
    }
    match offset {
        None => {}
        Some(0) => out.push_str(", tzinfo=datetime.timezone.utc"),
        Some(seconds) => {
            let (days, rest) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
            let mut parts = Vec::new();
            if days != 0 {
                parts.push(format!("days={days}"));
            }
            if rest != 0 {
                parts.push(format!("seconds={rest}"));
            }
            let _ = write!(
                out,
                ", tzinfo=datetime.timezone(datetime.timedelta({}))",
                parts.join(", ")
            );
        }
    }
    out.push(')');
}

/// `repr(value)`.
#[must_use]
pub fn repr(value: &Value) -> String {
    let mut out = String::new();
    write_repr(&mut out, value);
    out
}

fn write_repr(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("None"),
        Value::Bool(true) => out.push_str("True"),
        Value::Bool(false) => out.push_str("False"),
        Value::Int(digits) => out.push_str(digits),
        Value::Float(f) => out.push_str(&repr_float(*f)),
        Value::Str(s) => repr_str(out, s),
        Value::Date(d) => {
            let at = Clock::of(&format!("{d}T00:00:00"));
            let _ = write!(out, "datetime.date({}, {}, {})", at.year, at.month, at.day);
        }
        Value::DateTime { text, offset } => repr_datetime(out, text, *offset),
        Value::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_repr(out, item);
            }
            out.push(']');
        }
        Value::Map(pairs) => {
            out.push('{');
            for (i, (key, val)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_repr(out, key);
                out.push_str(": ");
                write_repr(out, val);
            }
            out.push('}');
        }
    }
}

/// `str(value)`: the text itself for a string, an ISO form for dates, `repr` for the rest.
#[must_use]
pub fn str_of(value: &Value) -> String {
    match value {
        Value::Str(s) => s.clone(),
        Value::Date(d) => d.clone(),
        Value::DateTime { text, offset } => {
            let at = Clock::of(text);
            let mut out = format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                at.year, at.month, at.day, at.hour, at.minute, at.second
            );
            if at.micro != 0 {
                let _ = write!(out, ".{:06}", at.micro);
            }
            if let Some(seconds) = offset {
                let sign = if *seconds < 0 { '-' } else { '+' };
                let total = seconds.abs();
                let _ = write!(out, "{sign}{:02}:{:02}", total / 3600, total % 3600 / 60);
                if total % 60 != 0 {
                    let _ = write!(out, ":{:02}", total % 60);
                }
            }
            out
        }
        other => repr(other),
    }
}

#[cfg(test)]
mod tests {
    use super::{Value, repr};

    #[test]
    fn repr_quotes_like_python() {
        let s = |t: &str| repr(&Value::Str(t.into()));
        assert_eq!(s("a"), "'a'");
        assert_eq!(s("it's"), "\"it's\"");
        assert_eq!(s("it's \"x\""), "'it\\'s \"x\"'");
        assert_eq!(s("a\tb\u{1}"), "'a\\tb\\x01'");
    }
}
