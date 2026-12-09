//! One line of a session as Python's `json.loads` reads it, for the values `serde_json` refuses and Python accepts:
//! `NaN`, `Infinity`, `-Infinity` and a number beyond `f64` read as `float('inf')` or `nan` there. They become the
//! `NONFINITE` string (Python's `float()` of such a cost is not finite either); a line with an integer of more than
//! 4300 digits is not JSON for Python 3.11+ (`ValueError`), so it is skipped.

use serde_json::Value;

/// The text a non-finite number is read as; `parse` accepts it only as a result's `total_cost_usd`.
pub(super) const NONFINITE: &str = "\u{0}python-non-finite";
const NONFINITE_JSON: &[u8] = b"\"\\u0000python-non-finite\"";
/// `sys.get_int_max_str_digits()` default.
const MAX_INT_DIGITS: usize = 4300;

pub(super) enum Line {
    /// Not JSON for Python either (`ValueError`, which `_events` skips).
    Skip,
    /// The value, and how many non-finite numbers were replaced by `NONFINITE`.
    Event(Value, usize),
    /// Python reads it, this port cannot (a lone surrogate escape, nesting past serde's limit).
    OnlyPython,
}

pub(super) fn read(line: &str) -> Line {
    match serde_json::from_str::<Value>(line) {
        Ok(value) => Line::Event(value, 0),
        Err(error) => {
            let message = error.to_string();
            if message.contains("out of range") || line.contains("NaN") || line.contains("Infinity")
            {
                return widen(line, &message);
            }
            refusal(line, &message)
        }
    }
}

fn refusal(line: &str, message: &str) -> Line {
    if message.contains("recursion limit") || line.to_ascii_lowercase().contains("\\ud") {
        Line::OnlyPython
    } else {
        Line::Skip
    }
}

fn widen(line: &str, message: &str) -> Line {
    match rewrite(line) {
        Rewritten::Huge => Line::Skip,
        Rewritten::Text(_, 0) => refusal(line, message),
        Rewritten::Text(text, count) => match serde_json::from_str::<Value>(&text) {
            Ok(value) => Line::Event(value, count),
            Err(error) => refusal(line, &error.to_string()),
        },
    }
}

enum Rewritten {
    Text(String, usize),
    Huge,
}

enum Number {
    Finite,
    NonFinite,
    Huge,
}

fn rewrite(line: &str) -> Rewritten {
    let bytes = line.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let (mut copied, mut at, mut count) = (0, 0, 0);
    while at < bytes.len() {
        let rest = &line[at..];
        let end = match bytes[at] {
            b'"' => {
                at = string_end(bytes, at);
                continue;
            }
            b'N' if rest.starts_with("NaN") => at + 3,
            b'I' if rest.starts_with("Infinity") => at + 8,
            b'-' if rest.starts_with("-Infinity") => at + 9,
            b'-' | b'0'..=b'9' => {
                let end = number_end(bytes, at);
                match classify(&line[at..end]) {
                    Number::Finite => {
                        at = end;
                        continue;
                    }
                    Number::Huge => return Rewritten::Huge,
                    Number::NonFinite => end,
                }
            }
            _ => {
                at += 1;
                continue;
            }
        };
        out.extend_from_slice(&bytes[copied..at]);
        out.extend_from_slice(NONFINITE_JSON);
        copied = end;
        at = end;
        count += 1;
    }
    out.extend_from_slice(&bytes[copied..]);
    Rewritten::Text(String::from_utf8(out).unwrap_or_default(), count)
}

/// The index after the closing quote of the string that opens at `start` (or the end of the line).
fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut at = start + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

fn number_end(bytes: &[u8], start: usize) -> usize {
    let mut at = start + 1;
    while at < bytes.len() && matches!(bytes[at], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
        at += 1;
    }
    at
}

fn classify(token: &str) -> Number {
    if !is_json_number(token) {
        return Number::Finite; // a syntax error stays one
    }
    let integer = !token.contains(['.', 'e', 'E']);
    if integer && token.trim_start_matches('-').len() > MAX_INT_DIGITS {
        return Number::Huge;
    }
    match token.parse::<f64>() {
        Ok(value) if value.is_infinite() => Number::NonFinite,
        _ => Number::Finite,
    }
}

/// The JSON grammar of a number: `-? (0 | [1-9][0-9]*) (. [0-9]+)? ([eE] [+-]? [0-9]+)?`.
fn is_json_number(token: &str) -> bool {
    let bytes = token.strip_prefix('-').unwrap_or(token).as_bytes();
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let int = digits(0);
    if int == 0 || (bytes[0] == b'0' && int > 1) {
        return false;
    }
    let mut at = int;
    if bytes.get(at) == Some(&b'.') {
        let frac = digits(at + 1);
        if frac == 0 {
            return false;
        }
        at += 1 + frac;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        let exp = digits(at);
        if exp == 0 {
            return false;
        }
        at += exp;
    }
    at == bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(line: &str) -> (Value, usize) {
        match read(line) {
            Line::Event(value, count) => (value, count),
            Line::Skip => panic!("skipped: {line}"),
            Line::OnlyPython => panic!("only python: {line}"),
        }
    }

    #[test]
    fn non_finite_numbers_become_the_marker() {
        for number in ["NaN", "Infinity", "-Infinity", "1e400", "-1e400", "1E+999"] {
            let (value, count) = event(&format!("{{\"c\": {number}, \"s\": \"NaN 1e400\"}}"));
            assert_eq!(
                (value["c"].as_str(), count),
                (Some(NONFINITE), 1),
                "{number}"
            );
            assert_eq!(value["s"], "NaN 1e400");
        }
        let big = format!("{{\"c\": {}}}", "9".repeat(400));
        assert_eq!(event(&big).1, 1);
    }

    #[test]
    fn what_python_also_refuses_is_skipped() {
        let huge = format!("{{\"c\": {}}}", "9".repeat(4301));
        for text in [
            "{",
            "NaN NaN",
            "{\"c\": 1.e999}",
            "{\"c\": 01e999}",
            "[1e400",
            &huge,
            "{\"c\": 1e-400, \"d\": ",
        ] {
            assert!(matches!(read(text), Line::Skip), "{text}");
        }
        assert_eq!(event("{\"c\": 1e-400}").0["c"].as_f64(), Some(0.0));
        assert!(matches!(
            read(&format!("{{\"c\": {}}}", "9".repeat(4300))),
            Line::Event(..)
        ));
    }

    #[test]
    fn what_only_python_reads_is_named() {
        let deep = "[".repeat(200) + &"]".repeat(200);
        for text in ["\"\\ud800\"", &deep, "[\"\\ud800\", NaN]"] {
            assert!(matches!(read(text), Line::OnlyPython), "{text}");
        }
    }
}
