//! What `mem init` decides before it writes: the folder as Python prints it, and whether the folder may become a
//! store (`admin._init_store_check`). Pure: the caller reads the folder and passes what it saw.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf, Prefix};

/// The names a folder may hold and still become a store (`admin._INIT_ALLOWED`).
const ALLOWED: [&str; 11] = [
    "mem-store.yaml",
    "topics.yaml",
    "literature",
    "knowledge",
    "research",
    "memories",
    "templates",
    "syntheses",
    ".git",
    ".gitignore",
    "README.md",
];

/// What the path names, following links (`Path.exists`, `Path.is_dir`).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Missing,
    /// With the names of its entries.
    Folder(Vec<OsString>),
    /// Exists and is not a folder.
    Other,
}

/// What the folder held when the call looked.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Seen {
    pub(super) kind: Kind,
    /// `mem-store.yaml` is a file.
    pub(super) marker: bool,
    /// One of `literature`, `knowledge`, `research`, `topics.yaml` exists.
    pub(super) holds_notes: bool,
}

/// What `init` does with the folder.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Refuse: the message after `mem: `, exit 2.
    Refuse(String),
    /// It is a store already: print the folder, exit 0.
    Existing,
    Create,
}

pub(super) fn decide(folder: &str, seen: &Seen) -> Verdict {
    match &seen.kind {
        Kind::Other => return Verdict::Refuse(format!("{folder} is not a folder")),
        Kind::Folder(names)
            if names
                .iter()
                .any(|name| !ALLOWED.iter().any(|ok| name == ok)) =>
        {
            return Verdict::Refuse(format!("{folder} is not empty and is not a store"));
        }
        _ => {}
    }
    if seen.marker {
        Verdict::Existing
    } else if seen.holds_notes {
        Verdict::Refuse(format!(
            "{folder} already holds a store without mem-store.yaml; it stays read-only (add the file by hand only if \
             you own it and mean to write to it)."
        ))
    } else {
        Verdict::Create
    }
}

/// `str(Path(raw))` on a POSIX system: empty and `.` components dropped, `..` kept, `//` kept at the start only
/// when it is exactly two slashes, an empty path is `.`.
pub(super) fn normalize(raw: &str) -> String {
    let slashes = raw.len() - raw.trim_start_matches('/').len();
    let prefix = match slashes {
        0 => "",
        2 => "//",
        _ => "/",
    };
    let parts: Vec<&str> = raw
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    match (prefix, parts.is_empty()) {
        ("", true) => ".".to_owned(),
        (prefix, _) => format!("{prefix}{}", parts.join("/")),
    }
}

/// `str(Path(raw))` on Windows for a relative path or one on a drive letter: `\` separators, empty and `.`
/// components dropped, `..` kept, an empty path is `.`. `None` for any other prefix (UNC, `\\?\`).
/// Only meaningful where `std` parses Windows paths.
pub(super) fn normalize_windows(raw: &str) -> Option<String> {
    let mut parts = PathBuf::new();
    for part in Path::new(raw).components() {
        match part {
            Component::CurDir => {}
            Component::Prefix(prefix) if !matches!(prefix.kind(), Prefix::Disk(_)) => return None,
            other => parts.push(other),
        }
    }
    let text = parts.to_str()?;
    Some(if text.is_empty() { "." } else { text }.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{Kind, Seen, Verdict, decide, normalize};
    use std::ffi::OsString;

    fn folder(names: &[&str], marker: bool, holds_notes: bool) -> Seen {
        Seen {
            kind: Kind::Folder(names.iter().map(OsString::from).collect()),
            marker,
            holds_notes,
        }
    }

    #[test]
    fn paths_print_as_pathlib_prints_them() {
        for (raw, shown) in [
            ("a//b/./c/", "a/b/c"),
            ("/", "/"),
            ("//", "//"),
            ("//x", "//x"),
            ("///x", "/x"),
            ("", "."),
            ("./", "."),
            ("../a/..", "../a/.."),
            ("/a/./b", "/a/b"),
        ] {
            assert_eq!(normalize(raw), shown, "{raw}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_print_as_pathlib_prints_them() {
        for (raw, shown) in [
            ("a//b/./c/", r"a\b\c"),
            (r"C:/x\.\y\", r"C:\x\y"),
            ("C:x", "C:x"),
            (r"\x", r"\x"),
            ("./", "."),
            ("..\\a/..", r"..\a\.."),
        ] {
            assert_eq!(
                super::normalize_windows(raw).as_deref(),
                Some(shown),
                "{raw}"
            );
        }
        assert_eq!(super::normalize_windows(r"\\server\share"), None);
    }

    #[test]
    fn a_missing_or_empty_or_partly_made_folder_is_created() {
        let missing = Seen {
            kind: Kind::Missing,
            marker: false,
            holds_notes: false,
        };
        assert_eq!(decide("s", &missing), Verdict::Create);
        let partial = folder(
            &["memories", "templates", ".git", "README.md"],
            false,
            false,
        );
        assert_eq!(decide("s", &partial), Verdict::Create);
    }

    #[test]
    fn a_store_with_its_marker_is_left_as_it_is() {
        let store = folder(&["mem-store.yaml", "topics.yaml", "knowledge"], true, true);
        assert_eq!(decide("s", &store), Verdict::Existing);
    }

    #[test]
    fn what_cannot_become_a_store_is_refused_in_order() {
        let refused = |seen: &Seen| match decide("s", seen) {
            Verdict::Refuse(message) => message,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            refused(&Seen {
                kind: Kind::Other,
                marker: false,
                holds_notes: false
            }),
            "s is not a folder"
        );
        // a stray file wins over the marker
        assert_eq!(
            refused(&folder(&["mem-store.yaml", "notes.txt"], true, false)),
            "s is not empty and is not a store"
        );
        assert!(
            refused(&folder(&["knowledge"], false, true))
                .starts_with("s already holds a store without mem-store.yaml; it stays read-only")
        );
    }
}
