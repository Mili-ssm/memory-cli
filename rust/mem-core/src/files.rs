//! File access shared by the record loaders: bounded reads, the `glob` of one folder, symlink checks. Names are
//! compared as `pathlib` does on the platform (case-insensitive on Windows only: `pathlib` asks `os.path.normcase`,
//! which lowercases on Windows and nowhere else, even on a case-insensitive macOS volume).
//!
//! A name that is not UTF-8 (possible on Unix) reads as Python's `surrogateescape` does: each invalid byte `b` is
//! the lone surrogate U+DC00+b. A Rust `String` cannot hold one, so such a byte is stood in for by the private
//! character U+10FF00+b (`escaped`); `escape_json` turns the stand-ins into `\udcXX` escapes in the canonical JSON,
//! and `code_points` gives the ordering Python sorts by.

pub mod body;

use crate::py::PyError;
use crate::py::json::surrogate_of;
use crate::py::repr::repr_str;
use sha1::{Digest, Sha1};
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

/// A link `open_nofollow` refused where the system gives no `ELOOP` (Windows): Python's `files._link_error` raises
/// `OSError(errno.ELOOP, "Too many levels of symbolic links", path)` there, and [`io_error`] words it so.
#[derive(Debug)]
pub struct LinkRefused(pub String);

impl std::fmt::Display for LinkRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: refusing to open through a symlink or junction",
            self.0
        )
    }
}

impl std::error::Error for LinkRefused {}

#[must_use]
pub fn io_error(path: &Path, error: &std::io::Error) -> PyError {
    if error
        .get_ref()
        .is_some_and(|inner| inner.downcast_ref::<LinkRefused>().is_some())
    {
        // `ELOOP` is Winsock's 10062 in Python's `errno` on Windows, the only system that makes this error
        let mut message = String::from("[Errno 10062] Too many levels of symbolic links: ");
        repr_str(&mut message, &path.to_string_lossy());
        return PyError::new("OSError", message);
    }
    let (name, mut message) = error_head(error);
    message.push_str(": ");
    repr_str(&mut message, &path.to_string_lossy());
    PyError::new(name, message)
}

/// The `OSError` of a process that cannot start, as the platform's Python words it: `Popen` names no file on
/// Windows, where `CreateProcess` fails with `[WinError N] text` (a program `std` does not find has no code at all,
/// which is the `ERROR_FILE_NOT_FOUND` of the call); everywhere else it is [`io_error`] of the program.
#[must_use]
pub fn spawn_error(program: &Path, error: &std::io::Error) -> PyError {
    spawn_error_on(cfg!(windows), program, error)
}

fn spawn_error_on(windows: bool, program: &Path, error: &std::io::Error) -> PyError {
    let code = error.raw_os_error().or_else(|| {
        (error.kind() == std::io::ErrorKind::NotFound).then_some(2) // ERROR_FILE_NOT_FOUND
    });
    match code {
        Some(code) if windows => {
            let coded = Win32Error::wrap(std::io::Error::from_raw_os_error(code));
            let (name, message) = error_head(&coded);
            PyError::new(name, message)
        }
        _ => io_error(program, error),
    }
}

/// The class and the `[Errno N] text` (`[WinError N] text` for a [`Win32Error`]) of an I/O error, before the path.
fn error_head(error: &std::io::Error) -> (&'static str, String) {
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
    let (errno, mut text) = match (win32, error.raw_os_error().and_then(crt_errno)) {
        (None, Some((errno, text))) => (format!("{errno}"), text.to_owned()),
        _ => (
            error
                .raw_os_error()
                .map_or(String::new(), |n| format!("{n}")),
            os_message(error),
        ),
    };
    if win32.is_some() {
        // Python trims the trailing dots and spaces of `FormatMessageW`'s text.
        text.truncate(
            text.trim_end_matches(|c: char| c == '.' || c.is_whitespace())
                .len(),
        );
    }
    (name, format!("[{tag} {errno}] {text}"))
}

/// Python's text of the `OSError` a failed replace raises (`[Errno 36] File name too long: '<temporary file>'`),
/// rebuilt from the error `tempfile` wraps (`<strerror> (os error N) at path "<temporary file>"`); the text as it
/// is when it has no such shape.
pub(crate) fn oserror_text(error: &std::io::Error) -> String {
    let text = error.to_string();
    let errno = text
        .split_once("(os error ")
        .and_then(|(_, rest)| rest.split_once(')'))
        .and_then(|(number, _)| number.parse::<i32>().ok());
    let path = text
        .split_once(" at path \"")
        .and_then(|(_, rest)| rest.strip_suffix('"'));
    match (errno, path) {
        // `tempfile` prints the path with `{:?}`, which escapes `\` and `"` (every `\` of a Windows path).
        (Some(errno), Some(path)) => {
            let path = path.replace("\\\\", "\\").replace("\\\"", "\"");
            io_error(Path::new(&path), &std::io::Error::from_raw_os_error(errno)).message
        }
        _ => text,
    }
}

/// On Windows, the `errno` and C text of a Win32 code as the C runtime reports it (`_dosmaperr`): Python's `open`
/// goes through the C runtime, so it prints `[Errno 13] Permission denied`, not the Win32 code and message `std`
/// gives. `None` elsewhere, and for a code this port has not met.
fn crt_errno(code: i32) -> Option<(i32, &'static str)> {
    if !cfg!(windows) {
        return None;
    }
    // ERROR_FILE_NOT_FOUND and ERROR_PATH_NOT_FOUND map to ENOENT, ERROR_ACCESS_DENIED to EACCES.
    match code {
        2 | 3 => Some((2, "No such file or directory")),
        5 => Some((13, "Permission denied")),
        _ => None,
    }
}

/// The `strerror` Python's `open` gives for an I/O error: on Windows the C runtime's text of the codes it maps
/// ([`crt_errno`]), elsewhere and for any other code [`os_message`].
#[must_use]
pub fn open_message(error: &std::io::Error) -> String {
    match error.raw_os_error().and_then(crt_errno) {
        Some((_, text)) => text.to_owned(),
        None => os_message(error),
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

/// `str(Path(raw))`: the text pathlib prints for a path (separators collapsed, `.` parts and a trailing slash
/// dropped). `None` when the text is not UTF-8, or on a form this port does not word: a POSIX path that starts with
/// exactly two slashes (pathlib keeps them) or, on Windows, any text that is not already in pathlib's form.
#[must_use]
pub fn path_text(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    if !cfg!(windows) && raw.starts_with("//") && !raw.starts_with("///") {
        return None;
    }
    let parts: PathBuf = path
        .components()
        .filter(|part| !matches!(part, std::path::Component::CurDir))
        .collect();
    let text = if parts.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        parts.to_str()?.to_owned()
    };
    (!cfg!(windows) || text == raw).then_some(text)
}

/// `path.is_file()`: a regular file, symlinks followed.
#[must_use]
pub fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// Whether `path.is_file()` / `is_dir()` raises in Python 3.12: any failure of `stat` other than a missing path or a
/// parent that is not a folder (3.13 reads it as `false`), so the caller leaves it to Python.
#[must_use]
pub fn stat_raises(path: &Path) -> bool {
    fs::metadata(path).is_err_and(|error| {
        !matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        )
    })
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

/// The order `sorted()` gives two relative paths (`/`-separated) as `pathlib` compares them: part by part, by code
/// point, and on Windows by the lowercased parts (`os.path.normcase`).
#[must_use]
pub fn path_order(left: &str, right: &str) -> std::cmp::Ordering {
    let parts = |path: &str| -> Vec<Vec<u32>> {
        path.split('/')
            .map(|part| {
                if cfg!(windows) {
                    code_points(&part.to_lowercase()).collect()
                } else {
                    code_points(part).collect()
                }
            })
            .collect()
    };
    parts(left).cmp(&parts(right))
}

/// The entries of `dir` whose name ends with `suffix` (`dir.glob("*<suffix>")`; hidden names match too), with their
/// names. A name that is not UTF-8 is skipped.
///
/// # Errors
/// A folder that exists and cannot be listed. A missing one, or a file, has no entries.
pub fn glob_suffix(dir: &Path, suffix: &str) -> std::io::Result<Vec<(String, PathBuf)>> {
    Ok(entries(dir)?
        .into_iter()
        .filter_map(|entry| {
            let name = name_text(&entry.file_name())?;
            let tail = name.get(name.len().checked_sub(suffix.len())?..)?;
            same_name(tail, suffix).then(|| (name, entry.path()))
        })
        .collect())
}

/// The entries of `dir` that can be read; none for a missing folder or a file.
fn entries(dir: &Path) -> std::io::Result<Vec<fs::DirEntry>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match fs::read_dir(dir) {
        Ok(found) => Ok(found.filter_map(Result::ok).collect()),
        Err(error) if matches!(error.kind(), NotFound | NotADirectory) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// The subfolders of `dir` (`dir.glob("*/")`, symlinks followed), with their names.
///
/// # Errors
/// As [`glob_suffix`].
pub fn subfolders(dir: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    Ok(entries(dir)?
        .into_iter()
        .filter_map(|entry| {
            let name = name_text(&entry.file_name())?;
            let path = entry.path();
            is_dir(&path).then_some((name, path))
        })
        .collect())
}

/// Whether a file or folder name equals `wanted` as `pathlib` compares it on this platform.
#[must_use]
pub fn is_named(name: &str, wanted: &str) -> bool {
    same_name(name, wanted)
}

#[cfg(unix)]
/// The stand-in character of an invalid byte `byte` (0x80 to 0xFF).
fn escaped(byte: u8) -> char {
    char::from_u32(crate::py::json::ESCAPE_BASE + u32::from(byte))
        .expect("a private-use code point")
}

/// A file name as Python's `str` reads it (`surrogateescape`), with the stand-ins described above.
#[must_use]
pub fn name_text(name: &OsStr) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut out = String::new();
        for chunk in name.as_bytes().utf8_chunks() {
            out.push_str(chunk.valid());
            out.extend(chunk.invalid().iter().map(|b| escaped(*b)));
        }
        Some(out)
    }
    #[cfg(not(unix))]
    {
        name.to_str().map(str::to_owned)
    }
}

/// Whether `text` holds the stand-in of an invalid byte (see [`name_text`]).
#[must_use]
pub fn has_stand_in(text: &str) -> bool {
    text.chars()
        .any(|c| crate::py::json::surrogate_of(c).is_some())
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
#[must_use]
pub fn without_verbatim(path: PathBuf) -> PathBuf {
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

/// `os.path.realpath(path, strict=True)`: the absolute path with every symlink followed. On Unix each component
/// keeps the spelling given unless it is a link, as Python's walk does; `canonicalize` would return the spelling
/// on disk, which differs on a case-insensitive volume (macOS). On Windows Python asks the system for the final
/// path, as `canonicalize` does.
///
/// # Errors
/// A component that does not exist or cannot be read, or more than 40 links.
pub(crate) fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(not(unix))]
    {
        path.canonicalize().map(without_verbatim)
    }
    #[cfg(unix)]
    {
        walk(path, true)
    }
}

/// `posixpath.realpath`'s walk. Not `strict`, a component that cannot be read counts as a plain name, as Python
/// 3.12-3.15 do, so a `..` after a missing folder or a dangling link still resolves what follows.
#[cfg(unix)]
fn walk(path: &Path, strict: bool) -> std::io::Result<PathBuf> {
    use std::path::Component;
    const PARENT: &str = "..";
    // Components still to walk, the next one last.
    fn push(pending: &mut Vec<std::ffi::OsString>, path: &Path) {
        for part in path.components().rev() {
            match part {
                Component::Normal(name) => pending.push(name.to_owned()),
                Component::ParentDir => pending.push(PARENT.into()),
                _ => {}
            }
        }
    }
    let mut pending = Vec::new();
    push(&mut pending, &std::path::absolute(path)?);
    let mut done = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = pending.pop() {
        if part == PARENT {
            done.pop();
            continue;
        }
        let next = done.join(&part);
        let target = match fs::symlink_metadata(&next) {
            Ok(meta) if meta.file_type().is_symlink() && links < 40 => fs::read_link(&next),
            Ok(meta) if meta.file_type().is_symlink() && strict => {
                return Err(std::io::Error::other("too many levels of symbolic links"));
            }
            Ok(_) => {
                done = next;
                continue;
            }
            Err(error) => Err(error),
        };
        match target {
            Ok(target) => {
                links += 1;
                if target.is_absolute() {
                    done = PathBuf::from("/");
                }
                push(&mut pending, &target);
            }
            Err(error) if strict => return Err(error),
            Err(_) => done = next,
        }
    }
    Ok(done)
}

/// The state-folder name of a resolved store path: `hashlib.sha1(text.encode()).hexdigest()[:12]`.
#[must_use]
pub fn store_hash(resolved: &str) -> String {
    format!("{:.12x}", Sha1::digest(resolved.as_bytes()))
}

/// `Path.resolve()` of a path that may not exist (`os.path.realpath` not strict).
#[must_use]
pub fn resolve(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    #[cfg(unix)]
    {
        walk(&absolute, false).unwrap_or(absolute)
    }
    #[cfg(not(unix))]
    {
        // The deepest existing ancestor resolved, the rest appended with its `.` and `..` folded away.
        use std::path::Component;
        let parts: Vec<Component> = absolute.components().collect();
        for existing in (1..=parts.len()).rev() {
            let prefix: PathBuf = parts[..existing].iter().collect();
            let Ok(mut done) = real_path(&prefix) else {
                continue;
            };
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
}

/// Which files the tests saw parsed into a record or a note, to bound the parses of a command.
#[cfg(test)]
pub(crate) mod parsed {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    static SEEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    pub(crate) fn note(path: &Path) {
        SEEN.lock().expect("unpoisoned").push(path.to_path_buf());
    }

    /// The parses of the files below `root` so far (other tests parse their own folders).
    pub(crate) fn below(root: &Path) -> usize {
        let root = root.canonicalize().expect("a folder");
        let seen = SEEN.lock().expect("unpoisoned");
        seen.iter()
            .filter(|path| {
                path.canonicalize()
                    .unwrap_or_else(|_| (*path).clone())
                    .starts_with(&root)
            })
            .count()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use super::oserror_text;
    #[cfg(unix)]
    use super::path_text;
    use super::{path_order, resolve, without_verbatim};
    use std::cmp::Ordering;
    use std::path::{Path, PathBuf};

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_listed_is_an_error_and_a_missing_one_is_empty() {
        use std::fs::Permissions;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("dir");
        let closed = dir.path().join("closed");
        std::fs::create_dir(&closed).expect("folder");
        assert!(super::glob_suffix(&dir.path().join("none"), ".md").is_ok_and(|f| f.is_empty()));
        std::fs::set_permissions(&closed, Permissions::from_mode(0o000)).expect("mode");
        // a process that may read anyway (root) cannot show the failure
        if std::fs::read_dir(&closed).is_err() {
            assert!(super::glob_suffix(&closed, ".md").is_err());
            assert!(super::subfolders(&closed).is_err());
        }
        std::fs::set_permissions(&closed, Permissions::from_mode(0o700)).expect("mode");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_prints_as_pathlib_prints_it() {
        for (raw, shown) in [
            ("a//b/", Some("a/b")),
            ("./a/./b", Some("a/b")),
            (".", Some(".")),
            ("", Some(".")),
            ("/", Some("/")),
            ("///a", Some("/a")),
            ("../x", Some("../x")),
            ("//a", None),
        ] {
            assert_eq!(path_text(Path::new(raw)).as_deref(), shown, "{raw:?}");
        }
    }

    #[test]
    fn paths_order_part_by_part_and_by_case_where_pathlib_does() {
        // a part compares before its continuation: `a/z` < `a-b/x` although `-` < `/`
        assert_eq!(path_order("a/z", "a-b/x"), Ordering::Less);
        // `B` (66) < `a` (97) on POSIX; pathlib lowercases on Windows only
        let upper_first = if cfg!(windows) {
            Ordering::Greater
        } else {
            Ordering::Less
        };
        assert_eq!(path_order("B.md", "a.md"), upper_first);
    }

    /// `tempfile`'s `{:?}` escapes are undone before `repr` quotes the path once, as Python does (errno 36 is
    /// ENAMETOOLONG on Linux only).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tempfile_error_reads_as_python_words_it() {
        let error = std::io::Error::other(r#"File name too long (os error 36) at path "a\\b\"c""#);
        assert_eq!(
            oserror_text(&error),
            r#"[Errno 36] File name too long: 'a\\b"c'"#
        );
    }

    /// A rename refused by Win32 reads as Python's `os.replace`: `[WinError 5]`, `FormatMessage`'s final dot trimmed;
    /// any other error reads as the C runtime words it (`[Errno 13] Permission denied`), the path as `repr` prints it.
    #[cfg(windows)]
    #[test]
    fn a_win32_error_is_worded_as_python_does() {
        use super::{Win32Error, io_error};
        let denied = || std::io::Error::from_raw_os_error(5);
        let path = Path::new("x");
        let renamed = io_error(path, &Win32Error::wrap(denied()));
        assert_eq!(renamed.message, "[WinError 5] Access is denied: 'x'");
        assert_eq!(
            io_error(path, &denied()).message,
            "[Errno 13] Permission denied: 'x'"
        );
    }

    /// `Popen` on Windows fails with `[WinError N] text` and no file name; `std` gives a program it does not find
    /// no code at all. Anywhere else the program is named, as `open` names it.
    #[test]
    fn a_failed_start_is_worded_as_the_platform_python_words_it() {
        use super::spawn_error_on;
        let program = Path::new("nope");
        let bare = std::io::Error::from(std::io::ErrorKind::NotFound);
        let coded = std::io::Error::from_raw_os_error(2);
        for error in [&bare, &coded] {
            let windows = spawn_error_on(true, program, error);
            assert_eq!(windows.name, "FileNotFoundError");
            assert!(
                windows.message.starts_with("[WinError 2] "),
                "{}",
                windows.message
            );
            assert!(!windows.message.contains("nope"), "{}", windows.message);
        }
        if cfg!(windows) {
            assert_eq!(
                spawn_error_on(true, program, &bare).message,
                "[WinError 2] The system cannot find the file specified"
            );
        }
        let other = spawn_error_on(false, program, &coded);
        assert!(other.message.starts_with("[Errno 2] "), "{}", other.message);
        assert!(other.message.ends_with(": 'nope'"), "{}", other.message);
    }

    /// Python's walk: links followed (relative, absolute, `..` after a link climbs from its target), other names
    /// kept as given, a loop refused.
    #[cfg(unix)]
    #[test]
    fn real_path_follows_links_as_python_does() {
        use super::real_path;
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let base = real_path(tmp.path()).unwrap();
        std::fs::create_dir_all(base.join("a/b")).unwrap();
        symlink("a/b", base.join("rel")).unwrap();
        symlink(base.join("a"), base.join("abs")).unwrap();
        symlink("loop", base.join("loop")).unwrap();
        assert_eq!(real_path(&base.join("rel/../b")).unwrap(), base.join("a/b"));
        assert_eq!(real_path(&base.join("abs/b")).unwrap(), base.join("a/b"));
        assert!(real_path(&base.join("a/missing")).is_err());
        assert!(real_path(&base.join("loop")).is_err());
        // not strict: a missing folder and a dangling link are plain names, what follows them still resolves
        symlink("gone", base.join("dangling")).unwrap();
        assert_eq!(resolve(&base.join("missing/../rel")), base.join("a/b"));
        assert_eq!(resolve(&base.join("dangling")), base.join("gone"));
        assert_eq!(resolve(&base.join("loop")), base.join("loop"));
    }

    #[cfg(unix)]
    #[test]
    fn invalid_bytes_read_as_surrogate_escapes() {
        use super::{code_points, escape_json, name_text};
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let name = name_text(OsStr::from_bytes(b"bad\xff\xe2\x82x.md")).expect("a name");
        assert_eq!(escape_json(&name), "bad\\udcff\\udce2\\udc82x.md");
        // a sequence cut off at the end of the name: each of its bytes is escaped
        let cut = name_text(OsStr::from_bytes(b"a\xe2\x82")).expect("a name");
        assert_eq!(escape_json(&cut), "a\\udce2\\udc82");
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
