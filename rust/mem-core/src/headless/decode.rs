//! Session output as text (`headless.py` `_decode`): UTF-8 whatever the locale, universal newlines, `errors` a
//! parameter, and a trailing multibyte character cut by a kill dropped.

use crate::py;
use std::fmt;

/// How invalid UTF-8 is read: `Strict` is Python's `errors=None` (the caller reports the failure), `Replace` is
/// `errors="replace"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Errors {
    Strict,
    Replace,
}

/// A `UnicodeDecodeError`: `start..end` are byte offsets in the whole output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError {
    pub byte: u8,
    pub start: usize,
    pub end: usize,
    pub reason: &'static str,
}

impl fmt::Display for DecodeError {
    /// Python's message: `'utf-8' codec can't decode byte 0xff in position 3: invalid start byte`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.end - self.start == 1 {
            write!(
                f,
                "'utf-8' codec can't decode byte {:#04x} in position {}: {}",
                self.byte, self.start, self.reason
            )
        } else {
            write!(
                f,
                "'utf-8' codec can't decode bytes in position {}-{}: {}",
                self.start,
                self.end - 1,
                self.reason
            )
        }
    }
}

fn reason(first: u8) -> &'static str {
    if matches!(first, 0x80..=0xC1 | 0xF5..) {
        "invalid start byte"
    } else {
        "invalid continuation byte"
    }
}

/// `_decode`: `data` as text. `complete = false` is a partial output (after a kill): an incomplete multibyte
/// sequence at its very end is dropped; every other invalid byte follows `errors`.
///
/// # Errors
/// `Errors::Strict` and an invalid sequence (or, when `complete`, a truncated one).
pub fn decode(data: &[u8], errors: Errors, complete: bool) -> Result<String, DecodeError> {
    let mut text = String::with_capacity(data.len());
    let mut at = 0;
    while at < data.len() {
        match std::str::from_utf8(&data[at..]) {
            Ok(valid) => {
                text.push_str(valid);
                break;
            }
            Err(error) => {
                let good = at + error.valid_up_to();
                text.push_str(std::str::from_utf8(&data[at..good]).unwrap_or_default());
                let bad = data[good];
                let Some(len) = error.error_len() else {
                    // truncated at the end of the data
                    if complete && errors == Errors::Strict {
                        return Err(DecodeError {
                            byte: bad,
                            start: good,
                            end: data.len(),
                            reason: "unexpected end of data",
                        });
                    }
                    if complete {
                        text.push('\u{FFFD}');
                    }
                    break;
                };
                if errors == Errors::Strict {
                    return Err(DecodeError {
                        byte: bad,
                        start: good,
                        end: good + len,
                        reason: reason(bad),
                    });
                }
                text.push('\u{FFFD}');
                at = good + len;
            }
        }
    }
    Ok(py::universal_newlines(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newlines_are_universal() {
        assert_eq!(
            decode(b"a\r\nb\rc\n", Errors::Strict, true).unwrap(),
            "a\nb\nc\n"
        );
    }

    #[test]
    fn strict_reports_python_messages() {
        let error = decode(b"ab\xffcd", Errors::Strict, true).unwrap_err();
        assert_eq!(
            error.to_string(),
            "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte"
        );
        let error = decode(b"\xe2\x28", Errors::Strict, true).unwrap_err();
        assert_eq!(
            error.to_string(),
            "'utf-8' codec can't decode byte 0xe2 in position 0: invalid continuation byte"
        );
        let error = decode(b"x\xe2\x82", Errors::Strict, true).unwrap_err();
        assert_eq!(
            error.to_string(),
            "'utf-8' codec can't decode bytes in position 1-2: unexpected end of data"
        );
    }

    #[test]
    fn replace_substitutes_each_invalid_sequence() {
        assert_eq!(
            decode(b"a\xffb\xe2\x28", Errors::Replace, true).unwrap(),
            "a\u{FFFD}b\u{FFFD}("
        );
        assert_eq!(
            decode(b"a\xe2\x82", Errors::Replace, true).unwrap(),
            "a\u{FFFD}"
        );
    }

    #[test]
    fn a_partial_output_drops_the_cut_character() {
        for errors in [Errors::Strict, Errors::Replace] {
            assert_eq!(decode(b"ok\n\xe2\x82", errors, false).unwrap(), "ok\n");
            assert_eq!(decode("é".as_bytes(), errors, false).unwrap(), "é");
        }
    }

    #[test]
    fn a_partial_output_still_refuses_or_replaces_other_invalid_bytes() {
        assert!(decode(b"a\xffb", Errors::Strict, false).is_err());
        assert!(decode(b"a\xff", Errors::Strict, false).is_err());
        assert_eq!(
            decode(b"a\xffb\xe2", Errors::Replace, false).unwrap(),
            "a\u{FFFD}b"
        );
    }
}
