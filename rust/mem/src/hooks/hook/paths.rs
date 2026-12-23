//! The paths a hook hands to a session, spelled as Python's `str(Path(text))` spells them on this system, and the
//! store paths that come from a config file or the default.

use mem_core::config::{self, Env};
use mem_core::platform::WINDOWS;
use std::path::Path;

/// `str(Path(path))`.
pub(in crate::hooks) fn spelled(path: &Path) -> String {
    spelled_for(WINDOWS, &path.to_string_lossy())
}

/// `str(PureWindowsPath(text))` with `windows`, else `str(PurePosixPath(text))`: empty and `.` components and a
/// trailing separator dropped; a POSIX root of exactly two slashes is kept; on Windows `/` is `\` and the drive or
/// share stays in front.
pub(in crate::hooks) fn spelled_for(windows: bool, text: &str) -> String {
    let (separator, text) = if windows {
        ('\\', text.replace('/', "\\"))
    } else {
        ('/', text.to_owned())
    };
    let (drive, root, rest) = if windows {
        split_windows(&text)
    } else if text.starts_with("//") && !text.starts_with("///") {
        ("", "//", &text[2..])
    } else if let Some(rest) = text.strip_prefix('/') {
        ("", "/", rest)
    } else {
        ("", "", text.as_str())
    };
    let parts: Vec<&str> = rest
        .split(separator)
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let joined = parts.join(&separator.to_string());
    if !drive.is_empty() || !root.is_empty() {
        format!("{drive}{root}{joined}")
    } else if joined.is_empty() {
        ".".to_owned()
    } else if windows && parts.first().is_some_and(|part| is_drive(part)) {
        format!(".\\{joined}") // a first component that reads as a drive
    } else {
        joined
    }
}

fn is_drive(part: &str) -> bool {
    part.chars().nth(1) == Some(':')
}

/// `ntpath.splitroot` of a text with `\` separators, with the root `pathlib` adds to a complete share name.
fn split_windows(text: &str) -> (&str, &str, &str) {
    if text.starts_with("\\\\") {
        let unc_device = text
            .get(..8)
            .is_some_and(|head| head.eq_ignore_ascii_case("\\\\?\\UNC\\"));
        let start = if unc_device { 8 } else { 2 };
        let Some(host) = text[start..].find('\\').map(|at| start + at) else {
            return (text, implied_root(text), "");
        };
        let Some(share) = text[host + 1..].find('\\').map(|at| host + 1 + at) else {
            return (text, implied_root(text), "");
        };
        return (&text[..share], "\\", &text[share + 1..]);
    }
    if let Some(rest) = text.strip_prefix('\\') {
        return ("", "\\", rest);
    }
    if is_drive(text) {
        let end = 1 + text.chars().next().map_or(0, char::len_utf8);
        let (drive, rest) = text.split_at(end);
        return rest
            .strip_prefix('\\')
            .map_or((drive, "", rest), |rest| (drive, "\\", rest));
    }
    ("", "", text)
}

/// The root `pathlib` gives a share or device name that has none of its own (`\\server\share`).
fn implied_root(drive: &str) -> &'static str {
    let parts: Vec<&str> = drive.split('\\').collect();
    let share = parts.len() == 4 && !matches!(parts[2], "?" | ".") && !parts[3].is_empty();
    if share || parts.len() == 6 { "\\" } else { "" }
}

/// `cwd.is_remote_or_device_path`: on Windows a UNC or device path, which a hook input must not make us touch.
pub(in crate::hooks) fn is_remote(value: &str) -> bool {
    let value = value.replace('/', "\\");
    WINDOWS && (value.starts_with("\\\\") || value.starts_with("\\??\\"))
}

/// The first line of the `store` config file; empty without one, and for a value no environment can hold (a NUL).
pub(in crate::hooks) fn configured_store(env: &Env) -> String {
    let store = config::config_store(WINDOWS, env);
    if store.contains('\0') {
        String::new()
    } else {
        store
    }
}

/// The marked default store, spelled.
pub(in crate::hooks) fn default_store(env: &Env) -> Option<String> {
    config::default_store_for(WINDOWS, env).map(|path| spelled(&path))
}

#[cfg(test)]
mod tests {
    use super::spelled_for;

    /// Expected values are `str(PurePosixPath(text))` of Python 3.12.
    #[test]
    fn the_posix_spelling_is_pathlibs() {
        for (text, spelled) in [
            ("//a", "//a"),
            ("//", "//"),
            ("///a", "/a"),
            ("////a/b", "/a/b"),
            ("//a/./b/", "//a/b"),
            ("/a//b/.", "/a/b"),
            ("/a/../b", "/a/../b"),
            ("/..", "/.."),
            ("./a", "a"),
            ("", "."),
            ("a\\b", "a\\b"),
        ] {
            assert_eq!(spelled_for(false, text), spelled, "{text}");
        }
    }

    /// Expected values are `str(PureWindowsPath(text))` of Python 3.12.
    #[test]
    fn the_windows_spelling_is_pathlibs() {
        for (text, spelled) in [
            ("C:/a//b/./c/", r"C:\a\b\c"),
            (r"C:\", r"C:\"),
            ("C:", "C:"),
            ("C:a/b", r"C:a\b"),
            ("/a/b", r"\a\b"),
            (r"\\server\share", "\\\\server\\share\\"),
            (r"\\server\share\x\", r"\\server\share\x"),
            ("//server/share/x", r"\\server\share\x"),
            (r"\\?\C:\a", r"\\?\C:\a"),
            ("a/b", r"a\b"),
            ("./c:/x", r".\c:\x"),
            ("", "."),
        ] {
            assert_eq!(spelled_for(true, text), spelled, "{text}");
        }
    }
}
