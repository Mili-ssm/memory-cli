//! `repr` of the scalars Python prints in error texts: `repr(str)` (quote choice, escapes, `str.isprintable`) and
//! `repr(float)` (shortest round-trip digits, `1e+16` exponent style), as `CPython`'s `unicode_repr` and `float_repr` do.

use std::fmt::Write;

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

/// `repr(text)` for a Python `str`.
#[must_use]
pub fn repr(text: &str) -> String {
    let mut out = String::new();
    repr_str(&mut out, text);
    out
}

pub(crate) fn repr_str(out: &mut String, text: &str) {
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
#[must_use]
#[expect(
    clippy::missing_panics_doc,
    reason = "`{:e}` always has an integer exponent"
)]
pub fn repr_float(number: f64) -> String {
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

#[cfg(test)]
mod tests {
    use super::repr_float;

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
}
