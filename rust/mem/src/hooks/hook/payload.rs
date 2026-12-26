//! The hook's input as `hooks/input.py` reads it: the decoded text, the JSON object in it and the folder it names.

pub(super) use super::input::decode;
use super::paths;
use mem_core::py::json::{OnlyPython, parse_wide};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// `parse_payload`: the JSON object in `text`; `None` when it is blank, not JSON or not an object.
///
/// `NaN` and the infinities read as stand-in numbers (a hook field is text or ignored, never a count of those), so a
/// payload that carries one is answered like any other. A lone surrogate escape reads as U+FFFD.
///
/// # Errors
/// [`OnlyPython`] for JSON whose value Python keeps and this reader cannot (a number out of range, nesting past 128).
pub(in crate::hooks) fn object(text: &str) -> Result<Option<Map<String, Value>>, OnlyPython> {
    Ok(match parse_wide(text)? {
        Some(Value::Object(map)) => Some(map),
        _ => None,
    })
}

/// The payload's `source` when it is text.
pub(in crate::hooks) fn source(payload: Option<&Map<String, Value>>) -> Option<&str> {
    payload?.get("source")?.as_str()
}

/// `cwd_of`: the payload's `cwd` when it is an existing local folder (spelled as Python's `Path` does), else the
/// current folder.
pub(in crate::hooks) fn project_folder(
    payload: Option<&Map<String, Value>>,
    current: &Path,
) -> PathBuf {
    let named = payload
        .and_then(|map| map.get("cwd"))
        .and_then(Value::as_str);
    folder_named(named, current)
}

/// Whether the hook has no folder to work in: the current folder is gone and the payload names no existing one
/// (`cwd_of` reads the current folder only then). A payload only Python reads is not decided here.
pub(in crate::hooks) fn folder_is_gone(text: &str) -> bool {
    if std::env::current_dir().is_ok() {
        return false;
    }
    let Ok(payload) = object(text) else {
        return false;
    };
    named_folder_is_gone(
        payload
            .as_ref()
            .and_then(|map| map.get("cwd"))
            .and_then(Value::as_str),
    )
}

/// [`folder_is_gone`] for the `cwd` text already taken from the payload.
pub(in crate::hooks) fn named_folder_is_gone(named: Option<&str>) -> bool {
    std::env::current_dir().is_err() && existing(named).is_none()
}

/// The `cwd` text when it names an existing folder; a UNC or device path is never touched.
fn existing(named: Option<&str>) -> Option<&str> {
    named.filter(|value| !value.is_empty() && !paths::is_remote(value) && Path::new(value).is_dir())
}

/// [`project_folder`] for the `cwd` text already taken from the payload. A relative folder is read from `current`.
pub(in crate::hooks) fn folder_named(named: Option<&str>, current: &Path) -> PathBuf {
    existing(named).map_or_else(
        || current.to_owned(),
        |folder| current.join(paths::spelled(Path::new(folder))),
    )
}

#[cfg(test)]
mod tests {
    use super::{decode, object, project_folder, source};
    use std::path::Path;

    #[test]
    fn decoding_drops_one_bom_and_replaces_bad_bytes() {
        assert_eq!(decode(b"\xef\xbb\xbf{}"), "{}");
        assert_eq!(decode(b"\xef\xbb\xbf\xef\xbb\xbf{}"), "\u{feff}{}");
        assert_eq!(decode(b"a\xffb"), "a\u{fffd}b");
    }

    #[test]
    fn only_an_object_is_a_payload() {
        assert!(object("").is_ok_and(|o| o.is_none()));
        assert!(object("[1]").is_ok_and(|o| o.is_none()));
        assert!(object("{").is_ok_and(|o| o.is_none()));
        assert!(object("{\"a\": 1}").is_ok_and(|o| o.is_some()));
        assert!(object("{\"a\": NaN}").is_ok_and(|o| o.is_some()));
        let lone = object("{\"a\": \"\\ud800\"}")
            .expect("json")
            .expect("an object");
        assert_eq!(lone["a"], "\u{fffd}");
        assert!(object("{\"a\": 1e999}").is_err());
    }

    #[test]
    fn the_source_must_be_text() {
        let text = |json: &str| object(json).expect("json");
        assert_eq!(
            source(text("{\"source\": \"startup\"}").as_ref()),
            Some("startup")
        );
        assert_eq!(source(text("{\"source\": 1}").as_ref()), None);
        assert_eq!(source(None), None);
    }

    #[test]
    fn the_folder_is_the_payload_one_only_when_it_exists() {
        let here = tempfile::tempdir().expect("temp dir");
        let current = here.path().join("current");
        let with = |cwd: &str| {
            let json = serde_json::json!({ "cwd": cwd }).to_string();
            project_folder(object(&json).expect("json").as_ref(), &current)
        };
        let folder = here.path().to_str().expect("utf-8");
        assert_eq!(with(folder), here.path());
        assert_eq!(with("/no/such/folder"), current);
        assert_eq!(with(""), current);
        for spelled in [
            format!("{folder}/"),
            format!("{folder}/."),
            format!("{folder}//./"),
        ] {
            assert_eq!(with(&spelled), here.path(), "{spelled}");
        }
        assert_eq!(project_folder(None, Path::new("x")), Path::new("x"));
    }
}
