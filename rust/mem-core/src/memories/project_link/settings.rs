//! The `mem-project.yaml` of a project's `.memory/` on its way into the store (`project_move.py`: `_mapping`,
//! `_merge_project_file`, `KNOWN_KEYS`). Python keeps the store's keys, adds the keys of the repository's file it reads
//! (`lifetimes`) and drops the rest, `link:` silently and any other key with a notice.
//!
//! Native for the settings this port writes as PyYAML does: `lifetimes` holding only whole numbers under plain names.
//! A file with any other value, a key that is not plain text, or text this port cannot parse is Python's.

use super::PROJECT_FILE;
use crate::platform::safe_io::replace_file;
use crate::yaml::{Layout, Profile, Value, dump, load};
use std::path::Path;

/// `project_file.MAX_BYTES`.
const MAX_BYTES: u64 = 4 * 1024;
/// `project_move.KNOWN_KEYS`.
const KNOWN: &str = "lifetimes";
/// Why a file is left behind (`why[rel]`).
pub(super) const UNREADABLE: &str = "cannot be read as settings";

/// What the project's own `mem-project.yaml` brings.
#[derive(Debug, Clone, Default)]
pub(super) enum Local {
    /// The project folder holds none.
    #[default]
    Absent,
    /// Too large, not UTF-8 or not a mapping: left behind, never merged.
    Unreadable,
    /// A mapping: the known keys it brings, and the other keys it drops (`link` aside).
    Readable {
        added: Vec<(Value, Value)>,
        dropped: Vec<String>,
    },
}

/// A key this port prints and compares as Python does: lowercase letters and `_`, no word YAML reads as a value.
fn plain_key(key: &str) -> bool {
    !key.is_empty()
        && key.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        && !["y", "n", "yes", "no", "on", "off", "true", "false", "null"].contains(&key)
}

fn text_key(pair: &(Value, Value)) -> Option<&str> {
    match &pair.0 {
        Value::Str(key) if key.bytes().all(|b| (0x20..0x7f).contains(&b)) => Some(key),
        _ => None,
    }
}

/// `lifetimes` as a mapping of whole numbers under plain names, the form `safe_dump` writes back unchanged.
fn plain_lifetimes(value: &Value) -> bool {
    matches!(value, Value::Map(pairs) if !pairs.is_empty() && pairs.iter().all(|(k, v)| {
        matches!(k, Value::Str(name) if plain_key(name)) && matches!(v, Value::Int(_))
    }))
}

/// `_mapping(local / PROJECT_FILE)` for the project folder. `None` for a file this port leaves to Python.
pub(super) fn read_local(local: &Path, present: bool) -> Option<Local> {
    if !present {
        return Some(Local::Absent);
    }
    let path = local.join(PROJECT_FILE);
    if std::fs::metadata(&path).ok()?.len() > MAX_BYTES {
        return Some(Local::Unreadable);
    }
    let Ok(text) = String::from_utf8(std::fs::read(&path).ok()?) else {
        return Some(Local::Unreadable);
    };
    // A text this port cannot parse may still be one PyYAML reads: Python's.
    let Value::Map(pairs) = load(&text, Profile::Safe).ok()? else {
        return Some(Local::Unreadable);
    };
    let mut added = Vec::new();
    let mut dropped = Vec::new();
    for pair in &pairs {
        match text_key(pair)? {
            "link" => {}
            KNOWN if plain_lifetimes(&pair.1) => added.push(pair.clone()),
            KNOWN => return None,
            other => dropped.push(other.to_owned()),
        }
    }
    Some(Local::Readable { added, dropped })
}

/// What the settings did to the report of a move.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    /// `moved` or `skipped` (the settings the store already held).
    pub moved: bool,
    /// The keys added to a file the store already had (`SettingsMerge.added`); `None` when the store had none.
    pub merged: Option<Vec<String>>,
}

/// `_merge_project_file` for a project file that is readable: the store's file (a bare link, or none) gains the keys it
/// lacks. Writes `target` only when it changes. The caller filed the unreadable file as left behind.
///
/// # Errors
/// The write failed.
pub(super) fn merge_into(target: &Path, added: &[(Value, Value)]) -> std::io::Result<Outcome> {
    let existing = match std::fs::read_to_string(target) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut merged = match existing.as_deref().map(|text| load(text, Profile::Safe)) {
        Some(Ok(Value::Map(pairs))) => pairs,
        _ => Vec::new(),
    };
    let names: Vec<String> = added
        .iter()
        .filter_map(|pair| text_key(pair).map(str::to_owned))
        .collect();
    merged.extend(added.iter().cloned());
    let outcome = Outcome {
        moved: !added.is_empty(),
        merged: existing.is_some().then_some(names),
    };
    if added.is_empty() {
        return Ok(outcome);
    }
    let text = dump(&Value::Map(merged), Layout::Block).map_err(std::io::Error::other)?;
    replace_file(target, text.as_bytes(), None)?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Local, merge_into, read_local};
    use std::path::Path;

    fn local_with(text: &[u8]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("mem-project.yaml"), text).unwrap();
        folder
    }

    fn read(text: &[u8]) -> Option<Local> {
        read_local(local_with(text).path(), true)
    }

    #[test]
    fn whole_number_lifetimes_are_added_and_the_other_keys_dropped() {
        let Some(Local::Readable { added, dropped }) =
            read(b"notes: x\nlifetimes: {forget_after: 12}\nlink: {remotes: []}\nzed: 1\n")
        else {
            panic!("not readable");
        };
        assert_eq!(added.len(), 1);
        assert_eq!(dropped, ["notes", "zed"]);
    }

    #[test]
    fn a_file_python_cannot_use_is_left_behind_and_one_this_port_cannot_read_is_python_s() {
        assert!(matches!(read(b"- a\n"), Some(Local::Unreadable)));
        assert!(matches!(read(b""), Some(Local::Unreadable)));
        assert!(matches!(read(b"a: \xff\n"), Some(Local::Unreadable)));
        assert!(matches!(read(&vec![b'#'; 5000]), Some(Local::Unreadable)));
        assert!(read(b"lifetimes: {a: 1.5}\n").is_none());
        assert!(read(b"a: [1\n").is_none());
        assert!(read(b"1: x\n").is_none());
        assert!(matches!(
            read_local(Path::new("/none"), false),
            Some(Local::Absent)
        ));
    }

    #[test]
    fn the_merge_writes_only_what_changes_and_keeps_the_store_link_first() {
        let Some(Local::Readable { added, .. }) = read(b"lifetimes: {forget_after: 12}\n") else {
            panic!("not readable");
        };
        let store = tempfile::tempdir().unwrap();
        let target = store.path().join("mem-project.yaml");
        let new = merge_into(&target, &added).unwrap();
        assert!(new.moved && new.merged.is_none());
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "lifetimes:\n  forget_after: 12\n"
        );
        std::fs::write(&target, "link:\n  remotes: []\n  aliases: []\n").unwrap();
        let old = merge_into(&target, &added).unwrap();
        assert_eq!(old.merged.as_deref(), Some(&["lifetimes".to_owned()][..]));
        assert!(
            std::fs::read_to_string(&target)
                .unwrap()
                .starts_with("link:\n")
        );
        assert!(!merge_into(&target, &[]).unwrap().moved);
    }
}
