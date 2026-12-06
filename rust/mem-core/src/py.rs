//! Python semantics the record loaders must reproduce: `str.strip`, `str.splitlines`, `repr` and `str` of a loaded
//! value (error texts quote them), truthiness, and `datetime.date.fromisoformat`. Nothing here is general: it covers
//! the values `yaml::load` builds.

use crate::yaml::Value;
use std::fmt::Write;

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

/// `str.strip()`.
#[must_use]
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `float(text)` for the forms a clock pin takes: surrounding whitespace is ignored and single underscores may sit
/// between digits (`1_000.5`); `None` where Python raises `ValueError`.
#[must_use]
pub fn float(text: &str) -> Option<f64> {
    let text = strip(text);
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

/// An integer's digits are all zero.
#[must_use]
pub fn is_zero_int(digits: &str) -> bool {
    digits.trim_start_matches('-').bytes().all(|b| b == b'0')
}

/// Characters `str.isprintable` refuses beyond ASCII; an approximation (no Unicode category tables in `std`): the
/// control, separator, format and private-use characters that matter, not every unassigned code point.
fn printable(c: char) -> bool {
    let n = u32::from(c);
    if n < 0x80 {
        return (0x20..0x7f).contains(&n);
    }
    !(c.is_control()
        || c.is_whitespace()
        || matches!(n,
            0xad | 0x600..=0x605 | 0x61c | 0x6dd | 0x70f | 0x180e | 0x200b..=0x200f | 0x202a..=0x202e
            | 0x2060..=0x2064 | 0x2066..=0x206f | 0xe000..=0xf8ff | 0xfeff | 0xfff9..=0xfffb
            | 0xfffe | 0xffff | 0xf0000..)
        || (n & 0xfffe) == 0xfffe)
}

fn repr_str(out: &mut String, text: &str) {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if printable(c) => out.push(c),
            c => {
                let n = u32::from(c);
                let _ = if n < 0x100 {
                    write!(out, "\\x{n:02x}")
                } else if n < 0x10000 {
                    write!(out, "\\u{n:04x}")
                } else {
                    write!(out, "\\U{n:08x}")
                };
            }
        }
    }
    out.push(quote);
}

/// Python's `repr(float)`: shortest round-trip digits, exponent form below 1e-4 and from 1e16 (`1e+22`, `1e-07`).
pub(crate) fn repr_float(number: f64) -> String {
    if number.is_nan() {
        return "nan".into();
    }
    if number.is_infinite() {
        return if number < 0.0 { "-inf" } else { "inf" }.into();
    }
    let sign = if number.is_sign_negative() { "-" } else { "" };
    if number == 0.0 {
        return format!("{sign}0.0");
    }
    // Rust's `{:e}` gives the shortest round-trip digits as `d.ddde<exp>`.
    let magnitude = number.abs();
    let shortest = format!("{magnitude:e}");
    // Both are shortest, but Rust breaks an exact tie upward and Python's `repr` to even: the exact formatter at the
    // same length rounds to even, so it wins whenever it still reads back as the same float.
    let precision = shortest.split_once('e').map_or(0, |(mantissa, _)| {
        mantissa.chars().filter(char::is_ascii_digit).count() - 1
    });
    let exact = format!("{magnitude:.precision$e}");
    let scientific = if exact.parse::<f64>() == Ok(magnitude) {
        exact
    } else {
        shortest
    };
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("`{:e}` always has an exponent");
    let exponent: i32 = exponent.parse().expect("`{:e}` exponents are integers");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let count = i32::try_from(digits.len()).expect("a float has at most 17 digits");
    if !(-4..16).contains(&exponent) {
        let rest = &digits[1..];
        let fraction = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        return format!(
            "{sign}{}{fraction}e{exponent_sign}{:02}",
            &digits[..1],
            exponent.abs()
        );
    }
    let point = exponent + 1; // digits before the decimal point
    let body = if point <= 0 {
        let zeros = "0".repeat(usize::try_from(-point).expect("point is not positive here"));
        format!("0.{zeros}{digits}")
    } else if point >= count {
        let zeros = "0".repeat(usize::try_from(point - count).expect("point is at least count"));
        format!("{digits}{zeros}.0")
    } else {
        let at = usize::try_from(point).expect("point is positive here");
        format!("{}.{}", &digits[..at], &digits[at..])
    };
    format!("{sign}{body}")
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

fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// Days since 1970-01-01 of an ISO date `YYYY-MM-DD` that `iso_date` produced.
#[must_use]
pub fn epoch_days(date: &str) -> Option<i64> {
    let part = |range: std::ops::Range<usize>| date.get(range).and_then(digits);
    Some(days_from_civil(part(0..4)?, part(5..7)?, part(8..10)?))
}

/// Monday = 0, as `date.weekday()`.
fn weekday(year: i64, month: i64, day: i64) -> i64 {
    (days_from_civil(year, month, day) + 3).rem_euclid(7)
}

fn digits(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn invalid(text: &str) -> String {
    format!(
        "Invalid isoformat string: {}",
        repr(&Value::Str(text.into()))
    )
}

fn calendar_date(year: i64, month: i64, day: i64) -> Result<String, String> {
    if !(1..=9999).contains(&year) {
        return Err(format!("year {year} is out of range"));
    }
    if !(1..=12).contains(&month) {
        return Err("month must be in 1..12".into());
    }
    let last = match month {
        2 if leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1..=last).contains(&day) {
        return Err("day is out of range for month".into());
    }
    Ok(format!("{year:04}-{month:02}-{day:02}"))
}

fn week_date(year: i64, week: i64, day: i64) -> Option<Result<String, String>> {
    let first = weekday(year, 1, 1);
    if year < 1 || !(1..=7).contains(&day) || !(1..=53).contains(&week) {
        return None;
    }
    if week == 53 && first != 3 && !(first == 2 && leap(year)) {
        return None;
    }
    let monday = days_from_civil(year, 1, 4) - weekday(year, 1, 4);
    let (y, m, d) = civil_from_days(monday + (week - 1) * 7 + day - 1);
    Some(calendar_date(y, m, d))
}

/// `datetime.date.fromisoformat(text)` as Python 3.12 reads it: the ISO text `YYYY-MM-DD`, or the error message.
///
/// # Errors
/// The `ValueError` message Python raises.
pub fn iso_date(text: &str) -> Result<String, String> {
    let ascii = text.is_ascii();
    let part =
        |range: std::ops::Range<usize>| ascii.then(|| text.get(range)).flatten().and_then(digits);
    let at = |index: usize| ascii.then(|| text.as_bytes().get(index).copied()).flatten();
    let parsed = match text.len() {
        10 if at(4) == Some(b'-') && at(7) == Some(b'-') => part(0..4)
            .zip(part(5..7))
            .zip(part(8..10))
            .map(|((y, m), d)| (y, m, d, false)),
        10 if at(4) == Some(b'-') && at(5) == Some(b'W') && at(8) == Some(b'-') => part(0..4)
            .zip(part(6..8))
            .zip(part(9..10))
            .map(|((y, w), d)| (y, w, d, true)),
        8 if at(4) == Some(b'-') && at(5) == Some(b'W') => {
            part(0..4).zip(part(6..8)).map(|(y, w)| (y, w, 1, true))
        }
        8 if at(4) == Some(b'W') => part(0..4)
            .zip(part(5..7))
            .zip(part(7..8))
            .map(|((y, w), d)| (y, w, d, true)),
        8 => part(0..4)
            .zip(part(4..6))
            .zip(part(6..8))
            .map(|((y, m), d)| (y, m, d, false)),
        7 if at(4) == Some(b'W') => part(0..4).zip(part(5..7)).map(|(y, w)| (y, w, 1, true)),
        _ => None,
    };
    match parsed {
        Some((y, m, d, false)) => calendar_date(y, m, d),
        Some((y, w, d, true)) => week_date(y, w, d).unwrap_or_else(|| Err(invalid(text))),
        None => Err(invalid(text)),
    }
}

#[cfg(test)]
mod tests {
    use super::{float, iso_date, line_count, repr, repr_float, splitlines, strip};
    use crate::yaml::Value;

    #[test]
    fn float_reads_what_python_float_reads() {
        for (text, want) in [
            ("1796544000", Some(1_796_544_000.0)),
            (" 1_000.5\n", Some(1000.5)),
            ("1e3", Some(1000.0)),
            ("-.5", Some(-0.5)),
        ] {
            assert_eq!(float(text), want, "{text:?}");
        }
        for text in ["", "_1", "1_", "1__0", "1_.5", "1._5", "1 0", "0x10", "1,5"] {
            assert_eq!(float(text), None, "{text:?}");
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
    fn float_repr_matches_python() {
        for (f, text) in [
            (1.0, "1.0"),
            (0.5, "0.5"),
            (1e16, "1e+16"),
            (1.5e-5, "1.5e-05"),
            (0.0001, "0.0001"),
            (123_456_789.125, "123456789.125"),
            (-0.0, "-0.0"),
            (1e15, "1000000000000000.0"),
            (1e-7, "1e-07"),
            // Exact tie: Python rounds the last digit to even where Rust's shortest output rounds up.
            (70_368_744_177_664.62, "70368744177664.62"),
            (f64::NAN, "nan"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            assert_eq!(repr_float(f), text);
        }
    }

    #[test]
    fn repr_quotes_like_python() {
        let s = |t: &str| repr(&Value::Str(t.into()));
        assert_eq!(s("a"), "'a'");
        assert_eq!(s("it's"), "\"it's\"");
        assert_eq!(s("it's \"x\""), "'it\\'s \"x\"'");
        assert_eq!(s("a\tb\u{1}"), "'a\\tb\\x01'");
    }

    #[test]
    fn python_whitespace_and_lines() {
        assert_eq!(strip("\u{1c} a \u{2003}"), "a");
        assert_eq!(line_count("a\r\nb\u{2028}c\n"), 3);
        assert_eq!(line_count(""), 0);
    }

    #[test]
    fn iso_dates_and_weeks() {
        assert_eq!(iso_date("20261205").as_deref(), Ok("2026-12-05"));
        assert_eq!(iso_date("2026-W50-5").as_deref(), Ok("2026-12-11"));
        assert_eq!(iso_date("2026W50").as_deref(), Ok("2026-12-07"));
        assert!(iso_date("2025-W53-1").is_err());
        assert_eq!(
            iso_date("2026-02-30"),
            Err("day is out of range for month".into())
        );
    }
}
