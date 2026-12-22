//! `\d` of a Python 3.12 `str` pattern: the decimal digits (category Nd) of Unicode 15.0, the version that
//! wrote the transcripts the tests were checked against. Each entry is the zero of a run of ten digits
//! (made with `unicodedata` of Python 3.12, which also showed no other Nd character exists).

const ZEROS: [u32; 68] = [
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66,
    0xde6, 0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
    0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10,
    0x104a0, 0x10d30, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450, 0x114d0, 0x11650,
    0x116c0, 0x11730, 0x118e0, 0x11950, 0x11c50, 0x11d50, 0x11da0, 0x11f50, 0x16a60, 0x16ac0,
    0x16b50, 0x1d7ce, 0x1d7d8, 0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0, 0x1e950,
    0x1fbf0,
];

/// Whether `c` is a decimal digit.
#[must_use]
pub(super) fn is_digit(c: char) -> bool {
    let c = c as u32;
    let at = ZEROS.partition_point(|&zero| zero <= c);
    at > 0 && c - ZEROS[at - 1] < 10
}

#[cfg(test)]
mod tests {
    use super::is_digit;

    #[test]
    fn decimal_digits_of_every_script_and_nothing_else() {
        assert!(
            is_digit('7') && is_digit('\u{663}') && is_digit('\u{ff19}') && is_digit('\u{1fbf9}')
        );
        assert!(
            !is_digit('a') && !is_digit('\u{b2}') && !is_digit('\u{66a}') && !is_digit('\u{ff1a}')
        );
    }
}
