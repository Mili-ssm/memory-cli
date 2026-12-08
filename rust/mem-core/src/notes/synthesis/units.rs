//! The units of a part and its fingerprint (`syntheses/units.py` `units` and `fingerprint`), for a part this port
//! judges as Python does: ASCII, no code, no carriage return and no link target with a `%` escape (Python reads
//! that unquoted). Any other part gives `None` and the command that asked hands the call to Python.

use super::references::{self, RefSpan};
use super::verdict::judged;
use sha2::{Digest, Sha256};
use std::fmt::Write;

/// The characters that separate a trailing reference from its sentence (`units._GAP`).
const GAP: &[u8] = b" \t,;";
const DIGEST_LENGTH: usize = 10;

fn read(text: &str) -> Option<references::Found> {
    if !judged(text) {
        return None;
    }
    let found = references::parse(text);
    (!found.unjudged).then_some(found)
}

/// The texts of the units of `text`, numbered from 1 in order (`units.units(text)[0]`); `None` for a part not judged.
pub(in crate::notes) fn unit_texts(text: &str) -> Option<Vec<&str>> {
    let found = read(text)?;
    Some(found.units.iter().map(|&(a, b)| &text[a..b]).collect())
}

/// `units._remove(text, 0, body_end, refs)`: the references dropped when trailing, else reduced to their label.
fn without_references(text: &str, end: usize, mut refs: Vec<RefSpan>) -> String {
    refs.sort_by_key(|r| r.start);
    let mut out = String::new();
    let mut pos = 0;
    for r in &refs {
        if r.trailing {
            let mut at = r.start;
            while at > pos && GAP.contains(&text.as_bytes()[at - 1]) {
                at -= 1;
            }
            out.push_str(text.get(pos..at).unwrap_or(""));
        } else {
            out.push_str(text.get(pos..r.start).unwrap_or(""));
            out.push_str(&text[r.start + 1..r.label_end]);
        }
        pos = r.end;
    }
    out.push_str(text.get(pos..end).unwrap_or(""));
    out
}

/// The first ten hex digits of the SHA-256 of `bytes` (`_hash`, and the digest of a note's file).
pub(in crate::notes) fn short_digest(bytes: &[u8]) -> String {
    let mut hex = String::new();
    for byte in Sha256::digest(bytes).iter().take(DIGEST_LENGTH / 2) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// `units.fingerprint`: a short hash of the text without its `Sources:` line, its references and surrounding
/// white space; `None` for a part not judged.
pub(in crate::notes) fn fingerprint(text: &str) -> Option<String> {
    let found = read(text)?;
    let body = without_references(text, found.body_end, found.refs);
    Some(short_digest(crate::py::strip(&body).as_bytes()))
}

#[cfg(test)]
mod tests;
