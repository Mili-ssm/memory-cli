//! Which characters a value that will be stored may not hold: the ones a reader cannot see or that move the text
//! around. Shared by the gate (default-ignorable characters hide a forbidden term) and the plan (nothing of the
//! web may smuggle one into a store).

/// Default-ignorable code points (Unicode `Default_Ignorable_Code_Point`): invisible, so a term may hide them. The
/// bidirectional controls are among them.
pub(super) fn ignorable(c: char) -> bool {
    matches!(u32::from(c),
        0xad | 0x34f | 0x61c | 0x115f | 0x1160 | 0x17b4 | 0x17b5 | 0x180b..=0x180f
        | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0x3164
        | 0xfe00..=0xfe0f | 0xfeff | 0xffa0 | 0xfff0..=0xfff8
        | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0000..=0xe0fff)
}

/// A control character (tab and line feed included), a default-ignorable one, or a line or paragraph separator.
#[must_use]
pub fn unfit(c: char) -> bool {
    c.is_control() || ignorable(c) || matches!(c, '\u{2028}' | '\u{2029}')
}

/// Why `value` may not be stored as it is: it holds a control, bidirectional or invisible character.
pub(super) fn stored_problem(value: &str) -> Option<&'static str> {
    value
        .chars()
        .any(unfit)
        .then_some("a value holds a control or invisible character")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_bidi_and_invisible_characters_are_refused_and_plain_text_is_not() {
        for bad in [
            "a\tb",
            "a\nb",
            "a\rb",
            "a\u{0}b",
            "a\u{7f}b",
            "a\u{85}b",
            "a\u{202e}b",
            "a\u{2066}b",
            "a\u{200b}b",
            "a\u{ad}b",
            "a\u{feff}b",
            "a\u{2028}b",
            "a\u{e0041}b",
        ] {
            assert!(stored_problem(bad).is_some(), "{bad:?}");
        }
        for fine in ["a b", "5\u{3bc}m \u{394}T", "Ł\u{f3}dź", "x\u{a0}y"] {
            assert_eq!(stored_problem(fine), None, "{fine:?}");
        }
    }
}
