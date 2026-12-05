//! File access shared by the record loaders: bounded reads, the `glob` of one folder, symlink checks. Names are
//! compared as `pathlib` does on the platform (case-insensitive on Windows and macOS).

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The largest memory file read (`memories.model.MAX_FILE_BYTES`): a repository's file can be any size.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// A read that failed, with the Python exception name and text the engine's error records carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadFailure {
    pub name: &'static str,
    pub message: String,
}

impl ReadFailure {
    fn new(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            name,
            message: message.into(),
        }
    }

    fn io(path: &Path, error: &std::io::Error) -> Self {
        let name = match error.kind() {
            std::io::ErrorKind::NotFound => "FileNotFoundError",
            std::io::ErrorKind::PermissionDenied => "PermissionError",
            _ => "OSError",
        };
        let errno = error
            .raw_os_error()
            .map_or(String::new(), |n| format!("{n}"));
        Self::new(
            name,
            format!(
                "[Errno {errno}] {}: '{}'",
                os_message(error),
                path.display()
            ),
        )
    }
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

/// `safe_io.read_bounded` then a UTF-8 decode: the text of a regular file of at most `limit` bytes. A project file is
/// never opened through a symlink; `follow_symlinks` is true for the global folder.
///
/// # Errors
/// The exception Python raises: too large, not a regular file or a symlink, undecodable, or an I/O error.
pub fn read_text_bounded(
    path: &Path,
    limit: u64,
    follow_symlinks: bool,
) -> Result<String, ReadFailure> {
    if !follow_symlinks && is_link(path) {
        return Err(ReadFailure::new(
            "UnsafePathError",
            format!("{} is a symlink", path.display()),
        ));
    }
    let file = fs::File::open(path).map_err(|e| ReadFailure::io(path, &e))?;
    let metadata = file.metadata().map_err(|e| ReadFailure::io(path, &e))?;
    if !metadata.is_file() {
        return Err(ReadFailure::new(
            "UnsafePathError",
            format!("{} is not a regular file", path.display()),
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| ReadFailure::io(path, &e))?;
    if bytes.len() as u64 > limit {
        return Err(ReadFailure::new(
            "FileTooLargeError",
            format!("larger than {} KiB, not read", MAX_FILE_BYTES / 1024),
        ));
    }
    decode_utf8(bytes)
}

/// `bytes.decode("utf-8")` with Python's `UnicodeDecodeError` text.
///
/// # Errors
/// The `UnicodeDecodeError` Python raises for the first invalid sequence.
pub fn decode_utf8(bytes: Vec<u8>) -> Result<String, ReadFailure> {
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
        ReadFailure::new(
            "UnicodeDecodeError",
            format!("'utf-8' codec can't decode {place}: {reason}"),
        )
    })
}

/// `path.is_symlink()`.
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
    if cfg!(any(windows, target_os = "macos")) {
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
            let name = entry.file_name().into_string().ok()?;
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
            let name = entry.file_name().into_string().ok()?;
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
