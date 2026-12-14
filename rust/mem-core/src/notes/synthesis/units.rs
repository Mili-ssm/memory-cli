//! The units of a part and its fingerprint (`syntheses/units.py` `units` and `fingerprint`), for a part this port
//! judges as Python does: characters whose class it knows (`chars.rs`) and no link target with a `%` escape that
//! Python decodes into a replacement character or a `#` (`py/quote.rs`). Code, carriage returns, Latin accents and
//! other escapes are read as Python reads them. Any other part gives `None` and the command that asked hands the
//! call to Python.

use super::chars::all_known;
use super::references::{self, RefSpan};
use super::verdict::judged;
use crate::py;
use crate::py::quote::unquote;
use crate::yaml::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// The characters that separate a trailing reference from its sentence (`units._GAP`).
const GAP: &[u8] = b" \t,;";
const DIGEST_LENGTH: usize = 10;

/// The parse of a text this port reads as Python does: every character known and no escape it cannot decode.
fn read(text: &str) -> Option<references::Found> {
    if !all_known(text) {
        return None;
    }
    let found = references::parse(text);
    (!found.undecodable).then_some(found)
}

/// The texts of the units of `text`, numbered from 1 in order (`units.units(text)[0]`); `None` for a part not judged.
pub(in crate::notes) fn unit_texts(text: &str) -> Option<Vec<&str>> {
    let found = read(text)?;
    Some(found.units.iter().map(|&(a, b)| &text[a..b]).collect())
}

/// `units._remove(text, lo, hi, refs)`: the references dropped when trailing, else reduced to their label.
pub(super) fn without_references(
    text: &str,
    (lo, end): (usize, usize),
    mut refs: Vec<&RefSpan>,
) -> String {
    refs.sort_by_key(|r| r.start);
    let mut out = String::new();
    let mut pos = lo;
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

/// `units.without_references(text)`: the body without its references, the `Sources:` line as it is; `None` for a
/// part not judged. Stricter than [`read`]: the edit guards that ask for it judge ASCII text with no code.
pub(super) fn without_all_references(text: &str) -> Option<String> {
    if !judged(text) {
        return None;
    }
    let found = references::parse(text);
    if found.unjudged {
        return None;
    }
    let body = without_references(text, (0, found.body_end), found.refs.iter().collect());
    Some(body + &text[found.body_end..])
}

/// The first ten hex digits of the SHA-256 of `bytes` (`_hash`, and the digest of a note's file).
pub(in crate::notes) fn short_digest(bytes: &[u8]) -> String {
    format!("{:.1$x}", Sha256::digest(bytes), DIGEST_LENGTH)
}

/// `units.fingerprint`: a short hash of the text without its `Sources:` line, its references and surrounding
/// white space; `None` for a part not judged.
pub(in crate::notes) fn fingerprint(text: &str) -> Option<String> {
    let found = read(text)?;
    let body = without_references(text, (0, found.body_end), found.refs.iter().collect());
    Some(short_digest(crate::py::strip(&body).as_bytes()))
}

/// `units._hash`: the digest of the stripped text.
fn hash(body: &str) -> String {
    short_digest(py::strip(body).as_bytes())
}

/// `units._note_key` for a target with no `%` escape: the normalized path of its file part.
pub(super) fn note_key(target: &str) -> String {
    normalized(target.split('#').next().unwrap_or(""))
}

/// `posixpath.normpath` of a relative path.
fn normalized(path: &str) -> String {
    let parts = references::normal_parts(path);
    if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}

/// `units._note_key(target)` with its unquoting: the key of a target as the note the `target` argument of
/// `note_fingerprint` names it. `None` where Python decodes an escape into a replacement character, or the path
/// is absolute (`posixpath.normpath` keeps its slashes).
fn exact_key(target: &str) -> Option<String> {
    let file = unquote(target.split('#').next().unwrap_or(""))?;
    let path = unquote(&file)?;
    if path.starts_with('/') {
        return None;
    }
    Some(normalized(&path))
}

/// The key a reference link names: `_note_key` of its `Unit.refs` entry, which `_file_part` has already unquoted.
fn reference_key(target: &str) -> Option<String> {
    exact_key(&unquote(target.split('#').next().unwrap_or(""))?)
}

/// The target of a reference link in `text`: `[label](target)` with `label_end` at the `]`.
fn target_of<'a>(text: &'a str, r: &RefSpan) -> &'a str {
    &text[r.label_end + 2..r.end - 1]
}

/// `units.note_fingerprint`: the stamp of one note in a part. `u:` plus a hash of the sorted units that cite the
/// note and the table rows, each as plain text with white space collapsed; the whole-part fingerprint for a note no
/// unit cites. `target` is the note as a reference names it. `None` for a part not judged.
pub(in crate::notes) fn note_fingerprint(text: &str, target: &str) -> Option<String> {
    let found = read(text)?;
    let key = exact_key(target)?;
    let keys = found
        .refs
        .iter()
        .map(|r| Some((r.start, reference_key(target_of(text, r))?)))
        .collect::<Option<HashMap<usize, String>>>()?;
    let owned = |(a, b): (usize, usize)| -> Vec<&RefSpan> {
        found
            .refs
            .iter()
            .filter(|r| r.start >= a && r.start < b)
            .collect()
    };
    let cites = |span: (usize, usize)| owned(span).iter().any(|r| keys[&r.start] == key);
    if !found.units.iter().any(|&span| cites(span)) {
        return fingerprint(text);
    }
    let mut picked: Vec<String> = found
        .units
        .iter()
        .filter(|&&(a, b)| {
            cites((a, b)) || text[a..b].trim_start_matches(py::is_space).starts_with('|')
        })
        .map(|&(a, b)| py::squash(&without_references(text, (a, b), owned((a, b)))))
        .collect();
    picked.sort();
    Some(format!("u:{}", hash(&picked.join("\n"))))
}

/// `units.fingerprint_legacy`: the stamp before references existed.
fn fingerprint_legacy(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let last = lines.iter().rposition(|line| !py::strip(line).is_empty());
    let kept = match last {
        Some(at) if lines[at].starts_with("Sources:") => &lines[..at],
        _ => &lines[..],
    };
    hash(&kept.join("\n"))
}

/// `units.is_current(stored, text, target)`: whether a note's `part_of_hash` matches the part; `None` for a part not judged.
pub(in crate::notes) fn is_current(
    stored: Option<&Value>,
    text: &str,
    target: &str,
) -> Option<bool> {
    let Some(Value::Str(stored)) = stored else {
        return Some(false);
    };
    if stored.starts_with("u:") {
        return Some(note_fingerprint(text, target)? == *stored);
    }
    let whole = fingerprint(text)?;
    Some(*stored == whole || *stored == fingerprint_legacy(text))
}

#[cfg(test)]
mod tests;
