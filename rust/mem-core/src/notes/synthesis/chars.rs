//! The characters beyond ASCII whose class this port knows as Python's `re` does (`\w`, `\s`, `\d`, `re.IGNORECASE`
//! on the letters of the abbreviations): Latin-1 Supplement, Latin Extended-A and -B, the General Punctuation block
//! and the currency symbols. A part with any other character is not judged where a class decides the verdict.
//! U+0130, U+0131 and U+017F are left out: Python's case-insensitive match equates them with `i` and `s`.

/// `\w` of a str pattern: a letter, a digit or `_` (for a character [`is_known`]).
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

/// Whether this port knows the class of `c`.
pub(super) fn is_known(c: char) -> bool {
    c.is_ascii()
        || (matches!(c, '\u{80}'..='\u{24f}' | '\u{2000}'..='\u{206f}' | '\u{20a0}'..='\u{20cf}')
            && !matches!(c, '\u{130}' | '\u{131}' | '\u{17f}'))
}

/// Whether every character of `text` is one this port knows.
pub(super) fn all_known(text: &str) -> bool {
    text.chars().all(is_known)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::py;

    // Generated from Python 3.15: the characters of the known ranges that `re.match(r"\w", c)` rejects.
    const NOT_WORD: [(u32, u32); 10] = [
        (0x80, 0xa9),
        (0xab, 0xb1),
        (0xb4, 0xb4),
        (0xb6, 0xb8),
        (0xbb, 0xbb),
        (0xbf, 0xbf),
        (0xd7, 0xd7),
        (0xf7, 0xf7),
        (0x2000, 0x206f),
        (0x20a0, 0x20cf),
    ];
    // `str.isspace()` over the same ranges.
    const SPACE: [u32; 17] = [
        0x85, 0xa0, 0x2000, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008, 0x2009,
        0x200a, 0x2028, 0x2029, 0x202f, 0x205f,
    ];

    #[test]
    fn known_characters_are_classed_as_python_classes_them() {
        let known = (0x80..0x250)
            .chain(0x2000..0x2070)
            .chain(0x20a0..0x20d0)
            .filter_map(char::from_u32)
            .filter(|c| is_known(*c));
        for c in known {
            let rejected = NOT_WORD.iter().any(|&(a, b)| (a..=b).contains(&(c as u32)));
            assert_eq!(is_word(c), !rejected, "{:#x}", c as u32);
            assert_eq!(
                py::is_space(c),
                SPACE.contains(&(c as u32)),
                "{:#x}",
                c as u32
            );
        }
    }

    #[test]
    fn unknown_characters_are_not_known() {
        for c in ['\u{131}', '\u{17f}', '\u{301}', '\u{4e2d}', '\u{663}'] {
            assert!(!is_known(c), "{c}");
        }
        assert!(all_known("Líneas \u{201c}x\u{201d} \u{a0}"));
    }
}
