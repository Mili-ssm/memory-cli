//! Character classes of a part's text, those of Python 3.12 (Unicode 15.0), the version that wrote the stores that
//! exist: Rust's own tables are newer and differ (U+093E, characters assigned after 15.0). The tables are generated
//! by `chars/gen_unicode15.py`, so every OS reads the same handle and the same word.

mod unicode15;

/// Whether `c` lies in one of the sorted, disjoint inclusive `ranges`.
fn in_ranges(ranges: &[(u32, u32)], c: char) -> bool {
    let c = c as u32;
    ranges
        .binary_search_by(|&(first, last)| {
            if c < first {
                std::cmp::Ordering::Greater
            } else if c > last {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// `\w` of a str pattern in Python 3.12: `str.isalnum()` or `_`.
#[must_use]
pub fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || (!c.is_ascii() && in_ranges(&unicode15::WORD, c))
}

/// Whether Unicode 15.0 assigns `c`; an unassigned character is no letter to Python 3.12 and drops out of a handle.
#[must_use]
pub fn is_assigned(c: char) -> bool {
    c.is_ascii() || in_ranges(&unicode15::ASSIGNED, c)
}

/// The closing quotes and brackets that may follow the punctuation of a sentence (`units._CLOSERS`).
#[must_use]
pub fn is_closer(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '\u{201d}' | '\u{2019}' | ')' | ']' | '\u{bb}'
    )
}

#[cfg(test)]
mod tests;
