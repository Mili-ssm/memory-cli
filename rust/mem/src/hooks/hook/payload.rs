//! The hook's input as `hooks/input.py` reads it: the decoded text, the JSON object in it and the folder it names.

pub(super) use super::input::decode;
use mem_core::platform::WINDOWS;
use mem_core::py::json::{OnlyPython, has_lone_surrogate, parse_wide};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// `parse_payload`: the JSON object in `text`; `None` when it is blank, not JSON or not an object.
///
/// `NaN` and the infinities read as stand-in numbers (a hook field is text or ignored, never a count of those), so a
/// payload that carries one is answered like any other.
///
/// # Errors
/// [`OnlyPython`] for JSON whose value Python keeps and this reader cannot (a lone surrogate escape, a number out of
/// range, nesting past 128).
pub(in crate::hooks) fn object(text: &str) -> Result<Option<Map<String, Value>>, OnlyPython> {
    if has_lone_surrogate(text) {
        return Err(OnlyPython);
    }
    Ok(match parse_wide(text)? {
        Some(Value::Object(map)) => Some(map),
        _ => None,
    })
}

/// The payload's `source` when it is text.
pub(in crate::hooks) fn source(payload: Option<&Map<String, Value>>) -> Option<&str> {
    payload?.get("source")?.as_str()
}

/// `cwd_of`: the payload's `cwd` when it is an existing folder (spelled as Python's `Path` does), else the current
/// folder. `None` for a relative folder, or a path this port cannot spell: Python answers then.
pub(in crate::hooks) fn project_folder(
    payload: Option<&Map<String, Value>>,
    current: &Path,
) -> Option<PathBuf> {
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
    std::env::current_dir().is_err()
        && !named.is_some_and(|value| !value.is_empty() && Path::new(value).is_dir())
}

/// [`project_folder`] for the `cwd` text already taken from the payload.
pub(in crate::hooks) fn folder_named(named: Option<&str>, current: &Path) -> Option<PathBuf> {
    let named = named
        .filter(|value| !value.is_empty())
        .map(Path::new)
        .filter(|folder| folder.is_dir());
    match named {
        None => Some(current.to_owned()),
        Some(folder) => folder
            .is_absolute()
            .then(|| pathlib_spelling(folder.to_str()?))
            .flatten(),
    }
}

/// `str(Path(text))` of an absolute POSIX path: empty and `.` components and a trailing slash dropped, and a root of
/// exactly two slashes kept (`None` on Windows, whose separators and drive rules this port does not model).
fn pathlib_spelling(text: &str) -> Option<PathBuf> {
    if WINDOWS {
        return None;
    }
    let root = if text.starts_with("//") && !text.starts_with("///") {
        "//"
    } else {
        "/"
    };
    let parts: Vec<&str> = text
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    Some(PathBuf::from(format!("{root}{}", parts.join("/"))))
}

#[cfg(test)]
mod tests {
    use super::{decode, object, source};
    #[cfg(unix)]
    use super::{pathlib_spelling, project_folder};
    #[cfg(unix)]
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
        assert!(object("{\"a\": \"\\ud800\"}").is_err());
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

    #[cfg(unix)]
    #[test]
    fn the_folder_is_the_payload_one_only_when_it_exists_and_python_spells_it_alike() {
        let here = tempfile::tempdir().expect("temp dir");
        let current = Path::new("/current");
        let with = |cwd: &str| {
            let json = serde_json::json!({ "cwd": cwd }).to_string();
            project_folder(object(&json).expect("json").as_ref(), current)
        };
        let folder = here.path().to_str().expect("utf-8");
        assert_eq!(with(folder).as_deref(), Some(here.path()));
        assert_eq!(with("/no/such/folder").as_deref(), Some(current));
        assert_eq!(with("").as_deref(), Some(current));
        assert_eq!(with(&format!("{folder}/")).as_deref(), Some(here.path()));
        assert_eq!(with(&format!("{folder}/.")).as_deref(), Some(here.path()));
        assert_eq!(with(&format!("{folder}//./")).as_deref(), Some(here.path()));
        assert_eq!(project_folder(None, current).as_deref(), Some(current));
    }

    /// Expected values are `str(PurePosixPath(text))` of Python 3.12.
    #[cfg(unix)]
    #[test]
    fn the_spelling_is_pathlibs_for_roots_and_dot_dot() {
        for (text, spelled) in [
            ("//a", "//a"),
            ("//", "//"),
            ("///a", "/a"),
            ("////a/b", "/a/b"),
            ("//a/./b/", "//a/b"),
            ("/a//b/.", "/a/b"),
            ("/a/../b", "/a/../b"),
            ("/..", "/.."),
        ] {
            assert_eq!(
                pathlib_spelling(text).as_deref(),
                Some(Path::new(spelled)),
                "{text}"
            );
        }
    }
}
