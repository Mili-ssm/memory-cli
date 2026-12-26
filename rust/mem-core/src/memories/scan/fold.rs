//! `_fold` and `term_hits`: which terms of the list a text holds, ignoring case, accents and line breaks.

use super::{Term, Uncertain};
use crate::py;
use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};

/// The code points on which the Unicode tables of this build (`unicode-normalization`, `caseless`) and those of
/// Python 3.12 to 3.15 (Unicode 15.0 to 17.0) disagree about NFKD, the combining class or the case folding: characters
/// added to Unicode after one of the two. A text or term with one of them is [`Uncertain`], because which answer
/// Python gives depends on its version. Sorted, so a lookup is a binary search; `tests/parity/test_scan.py` finds
/// every code point that disagrees with the Python running it and fails if one is missing here.
const UNVOUCHED: [(u32, u32); 47] = [
    (0x558, 0x558),
    (0x58b, 0x58c),
    (0x5c8, 0x5c9),
    (0x897, 0x897),
    (0x1acf, 0x1af0),
    (0x1c89, 0x1c89),
    (0x209d, 0x209f),
    (0xa7cb, 0xa7cc),
    (0xa7ce, 0xa7ce),
    (0xa7d2, 0xa7d2),
    (0xa7d4, 0xa7d4),
    (0xa7da, 0xa7da),
    (0xa7dc, 0xa7dc),
    (0xa7f1, 0xa7f1),
    (0x105c9, 0x105c9),
    (0x105e4, 0x105e4),
    (0x107bb, 0x107bf),
    (0x10d50, 0x10d65),
    (0x10d69, 0x10d6d),
    (0x10ecb, 0x10ecf),
    (0x10ef0, 0x10efb),
    (0x11383, 0x11383),
    (0x11385, 0x11385),
    (0x1138e, 0x1138e),
    (0x11391, 0x11391),
    (0x113c5, 0x113c5),
    (0x113c7, 0x113c8),
    (0x113ce, 0x113d0),
    (0x16121, 0x16128),
    (0x1612f, 0x1612f),
    (0x16d68, 0x16d6a),
    (0x16ea0, 0x16eb8),
    (0x1b123, 0x1b126),
    (0x1ccd6, 0x1ccf9),
    (0x1d127, 0x1d128),
    (0x1d250, 0x1d252),
    (0x1d25b, 0x1d25c),
    (0x1d25f, 0x1d25f),
    (0x1d280, 0x1d281),
    (0x1d6a6, 0x1d6a6),
    (0x1df95, 0x1df95),
    (0x1dfcd, 0x1dfff),
    (0x1e5ee, 0x1e5ef),
    (0x1e6e3, 0x1e6e3),
    (0x1e6e6, 0x1e6e6),
    (0x1e6ee, 0x1e6ef),
    (0x1e6f5, 0x1e6f5),
];

/// Whether the Unicode tables of this build and Python 3.12's agree on `c` (see [`UNVOUCHED`]).
pub(crate) fn vouched(c: char) -> bool {
    let n = u32::from(c);
    UNVOUCHED
        .binary_search_by(|&(first, last)| {
            if last < n {
                std::cmp::Ordering::Less
            } else if first > n {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_err()
}

/// `_fold`: NFKD, the combining marks dropped, `str.casefold`, then runs of white space made one space.
///
/// # Errors
/// [`Uncertain`] for a character the Unicode tables of this build may not agree on with Python's.
pub fn fold(text: &str) -> Result<String, Uncertain> {
    if !text.chars().all(vouched) {
        return Err(Uncertain(
            "a character added to Unicode after Python 3.12 may fold differently",
        ));
    }
    Ok(folded(text))
}

/// [`fold`] by this build's tables, whatever Python's say.
fn folded(text: &str) -> String {
    let bare: String = text
        .nfkd()
        .filter(|c| canonical_combining_class(*c) == 0)
        .collect();
    py::squash(&caseless::default_case_fold_str(&bare))
}

/// `term_hits`: the terms found in any text, or in all of them joined, in file order; a soft term with a kind counts
/// only for that kind. Any alphabet is compared, by this build's case folding.
///
/// # Errors
/// Never; the callers read a `Result`.
pub fn term_hits<'a>(
    texts: &[&str],
    terms: &'a [Term],
    kind: Option<&str>,
) -> Result<Vec<&'a Term>, Uncertain> {
    let mut items: Vec<String> = texts.iter().map(|text| folded(text)).collect();
    let joined = texts.join("\n");
    items.push(folded(&joined));
    let hits = terms.iter().filter(|term| {
        if term.kind.is_some() && term.kind.as_deref() != kind {
            return false;
        }
        let wanted = folded(&term.text);
        let found = !wanted.is_empty() && items.iter().any(|item| item.contains(&wanted));
        // a character the two Unicode versions fold differently is also found as it is written
        found || (!term.text.chars().all(vouched) && joined.contains(&term.text))
    });
    Ok(hits.collect())
}
