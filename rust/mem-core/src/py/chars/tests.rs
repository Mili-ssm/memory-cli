use super::unicode15::{SPACE, WORD};
use super::*;
use crate::py;

fn listed(ranges: &[(u32, u32)], code: u32) -> bool {
    ranges.iter().any(|&(a, b)| (a..=b).contains(&code))
}

/// Every code point, against the sets Python 3.12 gave (`chars/gen_unicode15.py`).
#[test]
fn the_word_characters_are_the_ones_python_3_12_matches() {
    for code in 0..=u32::from(char::MAX) {
        let Some(c) = char::from_u32(code) else {
            continue;
        };
        assert_eq!(is_word(c), listed(&WORD, code), "{code:#x}");
    }
}

#[test]
fn the_whitespace_is_the_one_python_3_12_accepts() {
    for code in 0..=u32::from(char::MAX) {
        let Some(c) = char::from_u32(code) else {
            continue;
        };
        assert_eq!(py::is_space(c), listed(&SPACE, code), "{code:#x}");
    }
}

#[test]
fn characters_on_which_rust_and_python_differ_follow_python() {
    // U+093E (a vowel sign) and U+0301 are marks, U+4E2D and U+663 are alphanumeric, U+209D is unassigned in 15.0
    for c in ['a', '_', '7', '\u{e9}', '\u{4e2d}', '\u{663}', '\u{131}'] {
        assert!(is_word(c), "{:#x}", c as u32);
    }
    for c in [
        ' ', '.', '\u{301}', '\u{93e}', '\u{a0}', '\u{201c}', '\u{20ac}', '\u{209d}', '\u{a7f1}',
    ] {
        assert!(!is_word(c), "{:#x}", c as u32);
    }
}

#[test]
fn a_character_unassigned_in_unicode_15_is_not_assigned() {
    for c in ['a', '\u{e9}', '\u{4e2d}', '\u{1f600}', '\u{e000}'] {
        assert!(is_assigned(c), "{:#x}", c as u32);
    }
    for c in ['\u{209d}', '\u{a7f1}', '\u{1ccd6}', '\u{1ccf9}', '\u{378}'] {
        assert!(!is_assigned(c), "{:#x}", c as u32);
    }
}
