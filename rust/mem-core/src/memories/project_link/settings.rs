//! The `mem-project.yaml` of a project's `.memory/` on its way into the store (`project_move.py`: `_mapping`,
//! `_merge_project_file`, `KNOWN_KEYS`). Python keeps the store's keys, adds the keys of the repository's file it reads
//! (`lifetimes`) and drops the rest, `link:` silently and any other key with a notice.
//!
//! Native for the settings this port writes as PyYAML does: `lifetimes` holding only scalars under plain names.
//! A file with any other value, a key that is not plain text, or text this port cannot parse (unless libyaml surely
//! refuses it: then it is left behind, as Python leaves it) is Python's.

use super::PROJECT_FILE;
use crate::platform::safe_io::replace_file;
use crate::py::json::Mode;
use crate::py::json::value::PyValue;
use crate::yaml::{Layout, Profile, Value, dump, load, pyyaml_error};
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

/// A scalar the emitter writes as `safe_dump` does: a number, a boolean, null, or printable ASCII text.
fn plain_scalar(value: &Value) -> bool {
    match value {
        Value::Int(_) | Value::Bool(_) | Value::Null | Value::Float(_) => true,
        Value::Str(text) => text.bytes().all(|b| (0x20..0x7f).contains(&b)),
        _ => false,
    }
}

/// `lifetimes` as a mapping of scalars under plain names, the form `safe_dump` writes back unchanged.
fn plain_lifetimes(value: &Value) -> bool {
    matches!(value, Value::Map(pairs) if !pairs.is_empty() && pairs.iter().all(|(k, v)| {
        matches!(k, Value::Str(name) if plain_key(name)) && plain_scalar(v)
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
    // A text this port cannot parse may still be one PyYAML reads: Python's, unless libyaml surely refuses it.
    let loaded = match load(&text, Profile::Safe) {
        Ok(loaded) => loaded,
        Err(_) if pyyaml_error(&text).is_some() => return Some(Local::Unreadable),
        Err(_) => return None,
    };
    let Value::Map(pairs) = loaded else {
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

/// How a merge changed the store's settings file (`SettingsMerge`).
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Merge {
    /// The keys the store's file held besides `link`.
    pub kept: Vec<String>,
    /// The keys of the project's settings the store's file lacked.
    pub added: Vec<String>,
    /// The keys both hold with different values: the key, the project's value and the store's, as `json.dumps` prints.
    pub dropped: Vec<(String, String, String)>,
}

/// What the settings did to the report of a move.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    /// `moved` or `skipped` (the settings the store already held).
    pub moved: bool,
    /// What the merge did to a file the store already had; `None` when the store had none.
    pub merged: Option<Merge>,
}

/// `old[k] != v` for two values of the settings: `None` where Python's cross-type equality (`1 == 1.0 == True`) is not
/// reproduced here.
fn same(a: &Value, b: &Value) -> Option<bool> {
    let number = |v: &Value| matches!(v, Value::Int(_) | Value::Float(_) | Value::Bool(_));
    Some(match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) | (Value::Str(x), Value::Str(y)) => x == y,
        #[allow(clippy::float_cmp, reason = "Python's `==`: NaN differs from itself")]
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::Map(x), Value::Map(y)) => {
            if x.len() != y.len() {
                return Some(false);
            }
            for (key, value) in x {
                let Some((_, other)) = y.iter().find(|(k, _)| k == key) else {
                    return Some(false);
                };
                if !same(value, other)? {
                    return Some(false);
                }
            }
            true
        }
        (x, y) if number(x) && number(y) => return None,
        _ => false,
    })
}

/// `json.dumps(value, default=str)` for the values of the settings this port holds.
fn json_text(value: &Value) -> Option<String> {
    fn py(value: &Value) -> Option<PyValue> {
        Some(match value {
            Value::Null => PyValue::Null,
            Value::Bool(b) => PyValue::Bool(*b),
            Value::Int(digits) => digits
                .parse()
                .map_or_else(|_| PyValue::Big(digits.clone()), PyValue::Int),
            Value::Float(f) => PyValue::Float(*f),
            Value::Str(text) => PyValue::Str(text.clone()),
            Value::Map(pairs) => PyValue::Dict(
                pairs
                    .iter()
                    .map(|(k, v)| match k {
                        Value::Str(key) => Some((key.clone(), py(v)?)),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()?,
            ),
            _ => return None,
        })
    }
    Some(py(value)?.dumps(Mode::Ascii))
}

/// `_merge_project_file`'s arithmetic: the store's document (every pair, `link` included) gains the pairs of `added`
/// whose key it lacks; the keys both hold with another value are reported as dropped. `None` where equality or the
/// words of the notice are not Python's to reproduce here.
pub(super) fn merged(
    old: &[(Value, Value)],
    added: &[(Value, Value)],
) -> Option<(Vec<(Value, Value)>, Merge)> {
    let mut doc = old.to_vec();
    let mut note = Merge {
        kept: old
            .iter()
            .filter_map(|pair| {
                text_key(pair)
                    .filter(|key| *key != "link")
                    .map(str::to_owned)
            })
            .collect(),
        ..Merge::default()
    };
    for pair in added {
        let key = text_key(pair)?;
        match old.iter().find(|(k, _)| *k == pair.0) {
            None => {
                doc.push(pair.clone());
                note.added.push(key.to_owned());
            }
            Some((_, kept)) if !same(kept, &pair.1)? => {
                note.dropped
                    .push((key.to_owned(), json_text(&pair.1)?, json_text(kept)?));
            }
            Some(_) => {}
        }
    }
    Some((doc, note))
}

/// `_merge_project_file` for a project file that is readable: the store's file gains the keys it lacks. Writes `target`
/// only when it changes. The caller filed the unreadable file as left behind.
///
/// # Errors
/// The write failed, or the store's file was not one [`merged`] holds (the preflight read it first).
pub(super) fn merge_into(target: &Path, added: &[(Value, Value)]) -> std::io::Result<Outcome> {
    let existing = match std::fs::read_to_string(target) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let old = match existing.as_deref().map(|text| load(text, Profile::Safe)) {
        Some(Ok(Value::Map(pairs))) => pairs,
        _ => Vec::new(),
    };
    let (doc, note) = merged(&old, added).ok_or_else(|| std::io::Error::other("settings"))?;
    let outcome = Outcome {
        moved: !note.added.is_empty(),
        merged: existing.is_some().then_some(note),
    };
    if !outcome.moved {
        return Ok(outcome);
    }
    let text = dump(&Value::Map(doc), Layout::Block).map_err(std::io::Error::other)?;
    replace_file(target, text.as_bytes(), None)?;
    Ok(outcome)
}

/// A store settings key and value this port reads and writes back as `safe_dump` does: plain names holding scalars or
/// mappings of them.
pub(super) fn plain_setting(pair: &(Value, Value)) -> bool {
    fn plain_value(value: &Value, depth: usize) -> bool {
        match value {
            Value::Map(pairs) => {
                depth > 0
                    && !pairs.is_empty()
                    && pairs.iter().all(|(k, v)| {
                        matches!(k, Value::Str(name) if plain_key(name))
                            && plain_value(v, depth - 1)
                    })
            }
            other => plain_scalar(other),
        }
    }
    matches!(&pair.0, Value::Str(name) if plain_key(name)) && plain_value(&pair.1, 3)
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
    fn scalar_lifetimes_of_any_type_are_added() {
        for text in [
            "lifetimes: {a: 1.5}\n",
            "lifetimes: {a: yes}\n",
            "lifetimes: {a: ~}\n",
            "lifetimes: {a: '1'}\n",
            "lifetimes: {a: 0o7}\n",
        ] {
            assert!(
                matches!(read(text.as_bytes()), Some(Local::Readable { .. })),
                "{text}"
            );
        }
    }

    #[test]
    fn a_file_python_cannot_use_is_left_behind_and_one_this_port_cannot_read_is_python_s() {
        assert!(matches!(read(b"- a\n"), Some(Local::Unreadable)));
        assert!(matches!(read(b""), Some(Local::Unreadable)));
        assert!(matches!(read(b"a: \xff\n"), Some(Local::Unreadable)));
        assert!(matches!(read(&vec![b'#'; 5000]), Some(Local::Unreadable)));
        assert!(matches!(read(b"a: [1\n"), Some(Local::Unreadable)));
        assert!(read(b"lifetimes: {a: [1]}\n").is_none());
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
        assert_eq!(
            old.merged.map(|note| note.added),
            Some(vec!["lifetimes".to_owned()])
        );
        assert!(
            std::fs::read_to_string(&target)
                .unwrap()
                .starts_with("link:\n")
        );
        assert!(!merge_into(&target, &[]).unwrap().moved);
    }
}
