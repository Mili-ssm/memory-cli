//! `int(text)` for a string, as `CPython` reads one: surrounding whitespace, a sign, and decimal digits of any
//! script (Unicode category `Nd`) with single underscores between them.

/// The code point of the digit zero of every `Nd` run (each run is ten consecutive code points) in Unicode 15.0,
/// the table of Python 3.12. The runs later Unicode versions add (Python 3.14 and 3.15) are left out: `int()`
/// refuses them on 3.12 and 3.13, so a number written with them is not one this port reads.
const ZEROS: [u32; 68] = [
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66,
    0xde6, 0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
    0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10,
    0x104a0, 0x10d30, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450, 0x114d0, 0x11650,
    0x116c0, 0x11730, 0x118e0, 0x11950, 0x11c50, 0x11d50, 0x11da0, 0x11f50, 0x16a60, 0x16ac0,
    0x16b50, 0x1d7ce, 0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0, 0x1e950,
    0x1fbf0,
];

/// The value of a decimal digit of any script.
fn digit(c: char) -> Option<u32> {
    let code = c as u32;
    let at = ZEROS.partition_point(|&zero| zero <= code).checked_sub(1)?;
    code.checked_sub(ZEROS[at]).filter(|&offset| offset < 10)
}

/// The most digits `int(text)` reads (`sys.int_info.default_max_str_digits`); leading zeros count, underscores do not.
const MAX_DIGITS: usize = 4300;

/// The sign and the decimal digits of `int(text)`, without leading zeros (`"0"` for zero); `None` where Python raises
/// `ValueError`, also for more than [`MAX_DIGITS`] digits.
fn parts(text: &str) -> Option<(bool, String)> {
    let text = super::strip_number(text);
    let (negative, body) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let mut digits = String::new();
    let (mut after_digit, mut seen) = (false, 0_usize);
    for c in body.chars() {
        match (digit(c), c) {
            (Some(d), _) => {
                seen += 1;
                if seen > MAX_DIGITS {
                    return None;
                }
                if d != 0 || !digits.is_empty() {
                    digits.push(char::from_digit(d, 10).expect("a decimal digit"));
                }
                after_digit = true;
            }
            (None, '_') if after_digit => after_digit = false,
            _ => return None,
        }
    }
    // an empty body, or a trailing underscore, is no number
    if !after_digit {
        return None;
    }
    if digits.is_empty() {
        digits.push('0');
    }
    Some((negative && digits != "0", digits))
}

/// `int(text)`; a value beyond `i128` saturates (the callers only compare it); `None` where Python raises
/// `ValueError`.
#[must_use]
pub fn int(text: &str) -> Option<i128> {
    let (negative, digits) = parts(text)?;
    let magnitude = digits.parse::<i128>().unwrap_or(i128::MAX);
    Some(if negative { -magnitude } else { magnitude })
}

/// `str(int(text))`, whatever the size; `None` where Python raises `ValueError`.
#[must_use]
pub fn int_text(text: &str) -> Option<String> {
    let (negative, digits) = parts(text)?;
    Some(if negative {
        format!("-{digits}")
    } else {
        digits
    })
}

#[cfg(test)]
mod tests {
    use super::{int, int_text};

    #[test]
    fn it_reads_what_python_int_reads_and_nothing_else() {
        for (text, value) in [
            (" 1_000 ", Some(1000)),
            ("+7", Some(7)),
            ("-5", Some(-5)),
            ("\u{0663}\u{0662}", Some(32)),
            ("\u{ff11}_\u{ff12}", Some(12)),
            ("\u{3000}4\u{a0}", Some(4)),
            ("\u{1c}1", None),
            ("1\u{1f}", None),
            ("", None),
            ("-", None),
            ("1__0", None),
            ("_1", None),
            ("1_", None),
            ("1.5", None),
            ("\u{00b2}", None),
            ("1 2", None),
            // digits Unicode 16 and 17 added: Python 3.12 and 3.13 refuse them
            ("\u{1e5f2}", None),
            ("\u{16d71}", None),
        ] {
            assert_eq!(int(text), value, "{text:?}");
        }
    }

    #[test]
    fn it_writes_the_number_as_str_does_at_any_size() {
        let past = "9".repeat(40);
        for (text, shown) in [
            ("-0", Some("0")),
            ("007", Some("7")),
            (" +1_0 ", Some("10")),
            ("\u{0663}", Some("3")),
            ("-\u{ff11}", Some("-1")),
            (past.as_str(), Some(past.as_str())),
            ("x", None),
        ] {
            assert_eq!(int_text(text).as_deref(), shown, "{text:?}");
        }
        assert_eq!(int(&past), Some(i128::MAX));
    }

    /// Python 3.12 refuses more than 4300 digits, leading zeros included and underscores not.
    #[test]
    fn it_refuses_more_digits_than_python_reads() {
        let zeros = |n: usize| "0".repeat(n);
        assert_eq!(int(&(zeros(4299) + "1")), Some(1));
        assert_eq!(int(&(zeros(4300) + "1")), None);
        assert_eq!(int(&(zeros(5000) + "1")), None);
        assert_eq!(int(&zeros(4300)), Some(0));
        assert_eq!(int(&zeros(4301)), None);
        assert_eq!(int(&"\u{0663}".repeat(4301)), None);
        assert_eq!(int(&(zeros(4300) + "_1")), None);
        assert_eq!(int(&("0_".repeat(2200) + "1")), Some(1));
        assert_eq!(int_text(&"1".repeat(4300)).map(|d| d.len()), Some(4300));
        assert_eq!(int_text(&"1".repeat(4301)), None);
    }
}
