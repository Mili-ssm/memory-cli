//! `units.is_current` for the stamps this port can judge without the unit parser.

use crate::py::strip;
use crate::yaml::Value;
use sha2::{Digest, Sha256};

/// `units._hash`: ten hex digits of the SHA-256 of the stripped text.
pub(super) fn hash(body: &str) -> String {
    let mut digest = format!("{:x}", Sha256::digest(strip(body).as_bytes()));
    digest.truncate(10);
    digest
}

/// The text of a part without its closing `Sources:` line (`fingerprint_legacy` hashes it).
fn without_sources(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    match lines.iter().rposition(|line| !strip(line).is_empty()) {
        Some(last) if lines[last].starts_with("Sources:") => lines[..last].join("\n"),
        _ => text.to_owned(),
    }
}

/// Whether a note's `part_of_hash` matches the part's text, for the note that no unit of the part may cite.
/// `None` when the answer needs the parsed units: the body holds a link, and the stamp is not the legacy one.
///
/// A body with no link has no unit that cites a note, so `fingerprint` equals the legacy one and a `u:` stamp
/// (never equal to a plain fingerprint) is not current.
#[must_use]
pub(super) fn is_current(stored: Option<&Value>, text: &str) -> Option<bool> {
    let Some(Value::Str(stored)) = stored else {
        return Some(false);
    };
    let body = without_sources(text);
    if *stored == hash(&body) {
        return Some(true);
    }
    if body.contains("](") {
        return None;
    }
    Some(false)
}
