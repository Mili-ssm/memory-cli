//! File access shared by the record loaders: bounded reads, the `glob` of one folder, symlink checks. Names are
//! compared as `pathlib` does on the platform (case-insensitive on Windows only: `pathlib` asks `os.path.normcase`,
//! which lowercases on Windows and nowhere else, even on a case-insensitive macOS volume).
//!
//! A name that is not UTF-8 (possible on Unix) reads as Python's `surrogateescape` does: each invalid byte `b` is
//! the lone surrogate U+DC00+b. A Rust `String` cannot hold one, so such a byte is stood in for by the private
//! character U+10FF00+b (`escaped`); `escape_json` turns the stand-ins into `\udcXX` escapes in the canonical JSON,
//! and `code_points` gives the ordering Python sorts by.

use crate::py::PyError;
use std::ffi::OsStr;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

/// The largest memory file read (`memories.model.MAX_FILE_BYTES`): a repository's file can be any size.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// The error of a Win32 call that Python makes directly (`os.replace` is `MoveFileExW`): Python words it
/// `[WinError N] text`, not the `[Errno N]` of the C runtime calls (`open`). The wrapped error keeps its kind.
#[derive(Debug)]
pub struct Win32Error(pub std::io::Error);

impl Win32Error {
    #[must_use]
    pub fn wrap(error: std::io::Error) -> std::io::Error {
        std::io::Error::new(error.kind(), Self(error))
    }
}

impl std::fmt::Display for Win32Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Win32Error {}

pub(crate) fn io_error(path: &Path, error: &std::io::Error) -> PyError {
    let name = match error.kind() {
        std::io::ErrorKind::NotFound => "FileNotFoundError",
        std::io::ErrorKind::PermissionDenied => "PermissionError",
        _ => "OSError",
    };
    let win32 = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Win32Error>());
    let (tag, error) = match win32 {
        Some(Win32Error(inner)) => ("WinError", inner),
        None => ("Errno", error),
    };
    let errno = error
        .raw_os_error()
        .map_or(String::new(), |n| format!("{n}"));
    let mut text = os_message(error);
    if win32.is_some() {
        // Python trims the trailing dots and spaces of `FormatMessageW`'s text.
        text.truncate(
            text.trim_end_matches(|c: char| c == '.' || c.is_whitespace())
                .len(),
        );
    }
    PyError::new(
        name,
        format!("[{tag} {errno}] {text}: '{}'", path.display()),
    )
}

/// The operating system's text of an I/O error (`strerror`), without Rust's ` (os error N)` suffix.
#[must_use]
pub fn os_message(error: &std::io::Error) -> String {
    let text = error.to_string();
    match text.rfind(" (os error ") {
        Some(at) => text[..at].to_owned(),
        None => text,
    }
}

/// `bytes.decode("utf-8")` with Python's `UnicodeDecodeError` text.
///
/// # Errors
/// The `UnicodeDecodeError` Python raises for the first invalid sequence.
pub fn decode_utf8(bytes: Vec<u8>) -> Result<String, PyError> {
    String::from_utf8(bytes).map_err(|error| {
        let at = error.utf8_error().valid_up_to();
        let bytes = error.as_bytes();
        let span = error.utf8_error().error_len().unwrap_or(bytes.len() - at);
        let reason = match error.utf8_error().error_len() {
            None => "unexpected end of data",
            Some(1) if matches!(bytes[at], 0x80..=0xc1 | 0xf5..=0xff) => "invalid start byte",
            Some(_) => "invalid continuation byte",
        };
        let place = if span == 1 {
            format!("byte 0x{:02x} in position {at}", bytes[at])
        } else {
            format!("bytes in position {at}-{}", at + span - 1)
        };
        PyError::new(
            "UnicodeDecodeError",
            format!("'utf-8' codec can't decode {place}: {reason}"),
        )
    })
}

/// `is_link`: a symlink, or on Windows a junction (`std` counts every name-surrogate reparse point as a symlink, which
/// the junction tag `IO_REPARSE_TAG_MOUNT_POINT` is).
#[must_use]
pub fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// `path.is_file()`: a regular file, symlinks followed.
#[must_use]
pub fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// `path.is_dir()`: a directory, symlinks followed.
#[must_use]
pub fn is_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_dir())
}

fn same_name(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

/// The entries of `dir` whose name ends with `suffix` (`dir.glob("*<suffix>")`; hidden names match too), with their
/// names. A name that is not UTF-8 is skipped. An unreadable folder has none.
#[must_use]
pub fn glob_suffix(dir: &Path, suffix: &str) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = name_text(&entry.file_name())?;
            let tail = name.get(name.len().checked_sub(suffix.len())?..)?;
            same_name(tail, suffix).then(|| (name, entry.path()))
        })
        .collect()
}

/// The subfolders of `dir` (`dir.glob("*/")`, symlinks followed), with their names.
#[must_use]
pub fn subfolders(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = name_text(&entry.file_name())?;
            let path = entry.path();
            is_dir(&path).then_some((name, path))
        })
        .collect()
}

/// Whether a file or folder name equals `wanted` as `pathlib` compares it on this platform.
#[must_use]
pub fn is_named(name: &str, wanted: &str) -> bool {
    same_name(name, wanted)
}

const ESCAPE_BASE: u32 = 0x10_ff00;

/// The lone surrogate U+DC80..=U+DCFF that Python holds where `c` is the stand-in of an invalid byte, else `None`.
#[must_use]
pub fn surrogate_of(c: char) -> Option<u32> {
    let n = u32::from(c);
    (ESCAPE_BASE + 0x80..=ESCAPE_BASE + 0xff)
        .contains(&n)
        .then(|| 0xdc00 + (n - ESCAPE_BASE))
}

#[cfg(unix)]
/// The stand-in character of an invalid byte `byte` (0x80 to 0xFF).
fn escaped(byte: u8) -> char {
    char::from_u32(ESCAPE_BASE + u32::from(byte)).expect("a private-use code point")
}

/// A file name as Python's `str` reads it (`surrogateescape`), with the stand-ins described above.
#[must_use]
pub fn name_text(name: &OsStr) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut rest = name.as_bytes();
        let mut out = String::new();
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(error) => {
                    let (valid, tail) = rest.split_at(error.valid_up_to());
                    out.push_str(&String::from_utf8_lossy(valid));
                    let bad = error.error_len().unwrap_or(tail.len());
                    out.extend(tail[..bad].iter().map(|b| escaped(*b)));
                    rest = &tail[bad..];
                }
            }
        }
        Some(out)
    }
    #[cfg(not(unix))]
    {
        name.to_str().map(str::to_owned)
    }
}

/// The code points of a name as Python compares them: a stand-in sorts as its lone surrogate U+DC00+b.
pub fn code_points(name: &str) -> impl Iterator<Item = u32> + '_ {
    name.chars()
        .map(|c| surrogate_of(c).unwrap_or_else(|| u32::from(c)))
}

/// `json` with every stand-in character written as the `\udcXX` escape of its surrogate.
#[must_use]
pub fn escape_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if let Some(surrogate) = surrogate_of(c) {
            let _ = write!(out, "\\u{surrogate:04x}");
        } else {
            out.push(c);
        }
    }
    out
}

/// Windows' `canonicalize` answers in verbatim form (`\\?\C:\x`, `\\?\UNC\server\share`), where Python's
/// `Path.resolve()` gives `C:\x` and `\\server\share`: drop the prefix so paths compare equal as text. Unchanged on Unix.
fn without_verbatim(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

/// `Path.resolve()` of a path that may not exist: made absolute, the deepest existing ancestor resolved, the rest
/// appended with its `.` and `..` folded away (as `os.path.realpath` does for a tail that is not there).
pub(crate) fn resolve(path: &Path) -> PathBuf {
    use std::path::Component;
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let parts: Vec<Component> = absolute.components().collect();
    for existing in (1..=parts.len()).rev() {
        let prefix: PathBuf = parts[..existing].iter().collect();
        let Ok(done) = prefix.canonicalize() else {
            continue;
        };
        let mut done = without_verbatim(done);
        let mut rest: Vec<&OsStr> = Vec::new();
        for part in &parts[existing..] {
            match part {
                Component::Normal(name) => rest.push(name),
                // `..` cancels the last name kept, else climbs out of the resolved part
                Component::ParentDir if rest.pop().is_none() => {
                    done.pop();
                }
                _ => {}
            }
        }
        return rest.into_iter().fold(done, |acc, part| acc.join(part));
    }
    absolute
}

#[cfg(test)]
mod tests {
    use super::{resolve, without_verbatim};
    use std::path::{Path, PathBuf};

    /// A rename refused by Win32 reads as Python's `os.replace`: `[WinError 5]`, `FormatMessage`'s final dot trimmed;
    /// any other error keeps the C runtime's `[Errno N]`.
    #[cfg(windows)]
    #[test]
    fn a_win32_error_is_worded_as_python_does() {
        use super::{Win32Error, io_error};
        let denied = || std::io::Error::from_raw_os_error(5);
        let path = Path::new("x");
        let renamed = io_error(path, &Win32Error::wrap(denied()));
        assert_eq!(renamed.message, "[WinError 5] Access is denied: 'x'");
        assert!(io_error(path, &denied()).message.starts_with("[Errno 5] "));
    }

    #[cfg(unix)]
    #[test]
    fn invalid_bytes_read_as_surrogate_escapes() {
        use super::{code_points, escape_json, name_text};
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let name = name_text(OsStr::from_bytes(b"bad\xff\xe2\x82x.md")).expect("a name");
        assert_eq!(escape_json(&name), "bad\\udcff\\udce2\\udc82x.md");
        // U+DCFF sorts after every valid character below it, as in Python.
        assert!(code_points(&name).any(|n| n == 0xdcff));
        assert_eq!(name_text(OsStr::new("ünï.md")).as_deref(), Some("ünï.md"));
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_is_a_link() {
        use super::is_link;
        let base = std::env::temp_dir().join(format!("mem-junction-{}", std::process::id()));
        let target = base.join("target");
        let junction = base.join("junction");
        std::fs::create_dir_all(&target).expect("target");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .expect("cmd runs");
        let linked = made.status.success() && is_link(&junction);
        let plain = is_link(&target);
        let _ = std::fs::remove_dir_all(&base);
        assert!(made.status.success(), "mklink /J failed");
        assert!(linked, "a junction must read as a link");
        assert!(!plain, "a plain folder is not a link");
    }

    #[test]
    fn verbatim_paths_lose_their_prefix_like_python_resolve() {
        for (raw, want) in [
            (r"\\?\C:\Users\x", r"C:\Users\x"),
            (r"\\?\UNC\server\share\x", r"\\server\share\x"),
            (r"\\?\Volume{1}\x", r"\\?\Volume{1}\x"),
            ("/home/x", "/home/x"),
        ] {
            assert_eq!(without_verbatim(raw.into()), PathBuf::from(want));
        }
    }

    #[test]
    fn resolve_makes_a_missing_path_absolute_and_folds_its_dots() {
        let here = resolve(Path::new("."));
        assert_eq!(resolve(Path::new("zz-missing")), here.join("zz-missing"));
        assert_eq!(resolve(Path::new("zz-missing/../b")), here.join("b"));
        assert_eq!(resolve(&here.join("a/./b/..")), here.join("a"));
    }
}
