//! Character classes of a part's text. Rust's Unicode tables stand for Python's `re` classes: the two differ only
//! on rare marks and on characters newer than one of the Python versions, which Python's own versions disagree on.

/// `\w` of a str pattern: a letter, a digit or `_` .
pub(super) fn is_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// The closing quotes and brackets that may follow the punctuation of a sentence (`units._CLOSERS`).
pub(super) fn is_closer(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '\u{201d}' | '\u{2019}' | ')' | ']' | '\u{bb}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_digits_of_any_script_are_word_characters_and_marks_are_not() {
        for c in ['a', '_', '7', '\u{e9}', '\u{4e2d}', '\u{663}', '\u{131}'] {
            assert!(is_word(c), "{:#x}", c as u32);
        }
        for c in [' ', '.', '\u{301}', '\u{a0}', '\u{201c}', '\u{20ac}'] {
            assert!(!is_word(c), "{:#x}", c as u32);
        }
    }
}
