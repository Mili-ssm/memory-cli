//! The private receipt of a split group (`split_transaction._receipt`, `_member`, `_read_receipt`):
//! `.split-history/GROUP.json`, checked field by field before it is used. An `Err` is the text of the refusal.
//! Receipts are the same JSON in both engines.

use crate::files;
use crate::platform::file_journal::sha256_hex;
use crate::platform::safe_io::{self, SafeIoError};
use crate::py::json::value::{PyValue, parse_value};
use base64::Engine;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The folder of the receipts, below the store.
pub(super) const HISTORY: &str = ".split-history";

/// One file of a split: its bytes before and after (`None`: absent).
pub(super) struct Member {
    pub rel: String,
    pub original: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

pub(super) struct Receipt {
    pub path: PathBuf,
    /// The text of the file, as it was read.
    pub bytes: Vec<u8>,
    data: PyValue,
    pub members: Vec<Member>,
}

impl Receipt {
    pub(super) fn applied(&self) -> bool {
        self.data.get("state").and_then(PyValue::as_text) == Some("applied")
    }

    /// The text that marks the group undone: the same object, in the same key order, as `json.dumps` writes it.
    pub(super) fn undone_text(&self) -> Vec<u8> {
        let mut data = self.data.clone();
        if let PyValue::Dict(pairs) = &mut data {
            for (_, value) in pairs.iter_mut().filter(|(key, _)| key == "state") {
                *value = PyValue::Str("undone".to_owned());
            }
        }
        data.dumps(crate::py::json::Mode::Ascii).into_bytes()
    }
}

pub(super) fn is_group(group: &str) -> bool {
    group.len() == 32
        && group
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn link_free(root: &Path, path: &Path) -> Result<(), String> {
    safe_io::refuse_symlink_chain(root, path).map_err(|error| match error {
        SafeIoError::Unsafe(text) | SafeIoError::TooLarge(text) => text,
        SafeIoError::Io(error) => files::io_error(path, &error).message,
    })
}

/// The receipt path of a valid group, with no link on its way.
pub(super) fn path_of(root: &Path, group: &str) -> Result<PathBuf, String> {
    if !is_group(group) {
        return Err("invalid split group".to_owned());
    }
    let path = root.join(HISTORY).join(format!("{group}.json"));
    link_free(root, &path)?;
    Ok(path)
}

/// `syntheses/NAME.md` or `knowledge/TOPIC/NAME.md` (not a README), spelled plainly, with no hidden part.
fn is_member_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    let note = |file: &str| file.as_bytes().ends_with(b".md");
    let shape = match parts.as_slice() {
        ["syntheses", file] => note(file),
        ["knowledge", _, file] => note(file) && *file != "README.md",
        _ => false,
    };
    shape
        && !(cfg!(windows) && name.contains('\\'))
        && parts
            .iter()
            .all(|part| !part.is_empty() && !part.starts_with('.'))
}

/// The bytes of a `null` or canonical base64 field; `Err` for any other value.
fn contents(value: Option<&PyValue>) -> Result<Option<Vec<u8>>, ()> {
    match value {
        Some(PyValue::Null) => Ok(None),
        Some(PyValue::Str(text)) => base64::engine::general_purpose::STANDARD
            .decode(text)
            .map(Some)
            .map_err(drop),
        _ => Err(()),
    }
}

fn member(root: &Path, row: &PyValue) -> Result<Member, String> {
    let entry = || "invalid split receipt entry".to_owned();
    let PyValue::Dict(pairs) = row else {
        return Err(entry());
    };
    let keys = ["path", "original", "after", "digest"];
    if pairs.len() != keys.len() || !keys.iter().all(|key| row.get(key).is_some()) {
        return Err(entry());
    }
    let rel = row
        .get("path")
        .and_then(PyValue::as_text)
        .ok_or_else(entry)?;
    if !is_member_name(rel) {
        return Err(format!("invalid split member path: {rel}"));
    }
    link_free(root, &root.join(rel))?;
    let bad = || format!("invalid split contents: {rel}");
    let original = contents(row.get("original")).map_err(|()| bad())?;
    let after = contents(row.get("after")).map_err(|()| bad())?;
    let digest = after
        .as_deref()
        .map_or(PyValue::Null, |data| PyValue::Str(sha256_hex(data)));
    if row.get("digest") != Some(&digest) {
        return Err(format!("invalid split digest: {rel}"));
    }
    Ok(Member {
        rel: rel.to_owned(),
        original,
        after,
    })
}

fn members(root: &Path, group: &str, data: &PyValue) -> Result<Vec<Member>, String> {
    let header = matches!(
        data.get("version"),
        Some(PyValue::Int(1) | PyValue::Bool(true))
    ) || data.get("version") == Some(&PyValue::Float(1.0));
    let state = data.get("state").and_then(PyValue::as_text);
    let rows = match data.get("entries") {
        Some(PyValue::List(rows)) if !rows.is_empty() => rows,
        _ => return Err("invalid split receipt".to_owned()),
    };
    if !header
        || data.get("group").and_then(PyValue::as_text) != Some(group)
        || !matches!(state, Some("applied" | "undone"))
    {
        return Err("invalid split receipt".to_owned());
    }
    let mut found: Vec<Member> = Vec::with_capacity(rows.len());
    for row in rows {
        let next = member(root, row)?;
        if found.iter().any(|each| each.rel == next.rel) {
            return Err(format!("duplicate split member: {}", next.rel));
        }
        found.push(next);
    }
    Ok(found)
}

/// Reads and checks the receipt of `group`.
pub(super) fn read(root: &Path, group: &str) -> Result<Receipt, String> {
    let path = path_of(root, group)?;
    let bytes = std::fs::read(&path).map_err(|error| {
        if error.kind() == ErrorKind::NotFound {
            format!("unknown split group {group}: no receipt {}", path.display())
        } else {
            files::io_error(&path, &error).message
        }
    })?;
    let damaged = || format!("invalid split receipt (not JSON): {}", path.display());
    let text = std::str::from_utf8(&bytes).map_err(|_| damaged())?;
    let data = parse_value(text).ok().flatten().ok_or_else(damaged)?;
    let members =
        members(root, group, &data).map_err(|why| format!("{why} in {}", path.display()))?;
    Ok(Receipt {
        path,
        bytes,
        data,
        members,
    })
}

#[cfg(test)]
mod tests {
    use super::{is_group, is_member_name};

    #[test]
    fn a_group_is_32_lowercase_hex_digits() {
        assert!(is_group(&"0a".repeat(16)));
        for bad in ["", "0a", &"0A".repeat(16), &"0g".repeat(16)] {
            assert!(!is_group(bad), "{bad}");
        }
    }

    #[test]
    fn a_member_python_applied_may_have_any_plain_name() {
        for ok in ["syntheses/ñ b.md", "knowledge/t/n.md"] {
            assert!(is_member_name(ok), "{ok}");
        }
        for bad in [
            "syntheses//a.md",
            "./syntheses/a.md",
            "syntheses/.md",
            "syntheses/a.md/",
            "knowledge/t/README.md",
            "knowledge/../a.md",
            "topics.yaml",
            "/syntheses/a.md",
        ] {
            assert!(!is_member_name(bad), "{bad}");
        }
    }
}
