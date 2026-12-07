//! Writes into memory folders that never follow a symlink (`core/safe_io.py`, without its sandbox part, which is
//! not platform code).
//!
//! A cloned repository can ship a `.memory/` folder with planted symlinks; a write that follows one would
//! overwrite a file elsewhere. Files are replaced through an unpredictable temporary name (a replace swaps a
//! symlink at the target itself, never what it points to; `tempfile` creates it with `O_EXCL`) and logs are
//! appended without following one. A replaced file is fsynced before the move, and on Unix its folder after.
//!
//! Known limit, same as Python: the no-follow opens guard only the last component (see `files`); a caller that
//! must refuse a symlinked parent folder calls `refuse_symlink_chain` first.
//!
//! Python's `closes the fd when fdopen fails` cases have no Rust counterpart: a `File` closes on drop.

use super::WINDOWS;
use super::files::{self, OpenFlags};
use super::modes;
use crate::files::{MAX_FILE_BYTES, decode_utf8, io_error, is_link};
use crate::py::PyError;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The failures a reader or checker reports (`UnsafePathError`, `FileTooLargeError` and any other `OSError`).
#[derive(Debug)]
pub enum SafeIoError {
    /// A path that is, or sits under, a symlink where the caller refuses one, or is not a regular file.
    Unsafe(String),
    /// A file larger than the cap a reader was given.
    TooLarge(String),
    Io(io::Error),
}

impl fmt::Display for SafeIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsafe(text) | Self::TooLarge(text) => f.write_str(text),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SafeIoError {}

impl From<io::Error> for SafeIoError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// `_open_regular`: open without blocking and without following a symlink (unless `follow_symlinks`), and check
/// the kind on the open handle, not on the path.
fn open_regular(path: &Path, follow_symlinks: bool) -> Result<File, SafeIoError> {
    let file = files::open_read(path, follow_symlinks).map_err(|error| {
        if files::is_link_refusal(&error) {
            SafeIoError::Unsafe(format!("{} is a symlink", path.display()))
        } else {
            SafeIoError::Io(error)
        }
    })?;
    if !file.metadata()?.is_file() {
        return Err(SafeIoError::Unsafe(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    Ok(file)
}

fn take(file: &mut impl Read, count: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    file.take(count).read_to_end(&mut data)?;
    Ok(data)
}

/// `safe_io.read_bounded`: the bytes of a regular file of at most `limit` bytes, never read whole otherwise.
///
/// # Errors
/// `Io(NotFound)` when it is missing, `Unsafe` when it is not a regular file (or is a symlink), `TooLarge` when
/// it is larger than `limit`.
pub fn read_bounded(
    path: &Path,
    limit: u64,
    follow_symlinks: bool,
) -> Result<Vec<u8>, SafeIoError> {
    let mut file = open_regular(path, follow_symlinks)?;
    let data = take(&mut file, limit + 1)?;
    if data.len() as u64 > limit {
        return Err(SafeIoError::TooLarge(format!(
            "{} is larger than {limit} bytes",
            path.display()
        )));
    }
    Ok(data)
}

/// `safe_io.read_bounded` then a UTF-8 decode, with the exception Python raises: the text of a regular file of at
/// most `limit` bytes. A project file is never opened through a symlink; `follow_symlinks` is true for the global
/// folder.
///
/// # Errors
/// Too large, not a regular file or a symlink, undecodable, or an I/O error, each as the `PyError` Python raises.
pub fn read_text_bounded(
    path: &Path,
    limit: u64,
    follow_symlinks: bool,
) -> Result<String, PyError> {
    match read_bounded(path, limit, follow_symlinks) {
        Ok(bytes) => decode_utf8(bytes),
        Err(SafeIoError::Unsafe(text)) => Err(PyError::new("UnsafePathError", text)),
        Err(SafeIoError::TooLarge(_)) => Err(PyError::new(
            "FileTooLargeError",
            format!("larger than {} KiB, not read", MAX_FILE_BYTES / 1024),
        )),
        Err(SafeIoError::Io(error)) => Err(open_error(path, &error)),
    }
}

/// The text of a failed `os.open`. On Windows Python opens through the C runtime, which reports `errno` values
/// with their C texts (`[Errno 2] No such file or directory`), not the Win32 code and message `std` gives.
fn open_error(path: &Path, error: &std::io::Error) -> PyError {
    if WINDOWS {
        // ERROR_FILE_NOT_FOUND and ERROR_PATH_NOT_FOUND map to ENOENT, ERROR_ACCESS_DENIED to EACCES.
        let crt = match error.raw_os_error() {
            Some(2 | 3) => Some(("FileNotFoundError", 2, "No such file or directory")),
            Some(5) => Some(("PermissionError", 13, "Permission denied")),
            _ => None,
        };
        if let Some((name, errno, text)) = crt {
            return PyError::new(
                name,
                format!("[Errno {errno}] {text}: '{}'", path.display()),
            );
        }
    }
    io_error(path, error)
}

/// `safe_io.read_tail`: the last `limit` bytes of a regular file, opened like `read_bounded`, without the first
/// line when the file is longer and the cut falls inside it: only whole lines are returned.
///
/// # Errors
/// As `read_bounded`, without `TooLarge`.
pub fn read_tail(path: &Path, limit: u64) -> Result<Vec<u8>, SafeIoError> {
    let mut file = open_regular(path, false)?;
    let size = file.metadata()?.len();
    if size <= limit {
        return Ok(take(&mut file, limit + 1)?);
    }
    file.seek(SeekFrom::Start(size - limit - 1))?;
    let data = take(&mut file, limit + 1)?;
    if data.first() == Some(&b'\n') {
        return Ok(data[1..].to_vec());
    }
    Ok(data
        .iter()
        .position(|&byte| byte == b'\n')
        .map_or_else(Vec::new, |cut| data[cut + 1..].to_vec()))
}

/// `_default_mode`: the mode of `path` when it is a regular file, else `0o666 & ~umask`.
fn default_mode(path: &Path) -> u32 {
    let fresh = 0o666 & !modes::umask();
    let Ok(info) = path.symlink_metadata() else {
        return fresh;
    };
    if !info.is_file() {
        return fresh;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        info.permissions().mode() & 0o7777
    }
    #[cfg(not(unix))]
    {
        fresh
    }
}

/// `safe_io.replace_file`: write `data` to a fresh temporary file beside `path`, fsync it, then move it over
/// `path`. The mode is `mode` when given, else the one `path` has when it is a regular file, else
/// `0o666 & ~umask`.
///
/// # Errors
/// Any I/O error; the temporary file is removed first.
pub fn replace_file(path: &Path, data: &[u8], mode: Option<u32>) -> io::Result<()> {
    let mode = mode.unwrap_or_else(|| default_mode(path));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let (mut file, temp) = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(".tmp")
        .tempfile_in(folder)?
        .into_parts();
    file.write_all(data)?;
    modes::chmod_file(&file, mode)?;
    file.sync_all()?;
    drop(file);
    files::replace(&temp, path)?;
    let _ = temp.keep(); // moved: nothing left to remove
    // Python does not fsync at all; this makes the rename itself durable. Its error is ignored on purpose: the
    // replace already happened and is atomic, and some filesystems refuse to sync a folder.
    #[cfg(unix)]
    let _ = File::open(folder).and_then(|dir| dir.sync_all());
    Ok(())
}

/// `safe_io.append_text`: append `text` to `path`, creating it with mode 0o644; a symlink at `path` is an error.
///
/// # Errors
/// The open or write error.
pub fn append_text(path: &Path, text: &str) -> io::Result<()> {
    let mut file = files::open_nofollow(path, OpenFlags::APPEND_CREATE.with_mode(0o644))?;
    file.write_all(text.as_bytes())
}

/// `safe_io.refuse_symlink_chain`: `Unsafe` when `root` or any component of `path` below `root` is a symlink.
///
/// # Errors
/// `Unsafe`, with the offending path.
pub fn refuse_symlink_chain(root: &Path, path: &Path) -> Result<(), SafeIoError> {
    if is_link(root) {
        return Err(SafeIoError::Unsafe(format!(
            "{} is a symlink",
            root.display()
        )));
    }
    let Ok(below) = path.strip_prefix(root) else {
        return Err(SafeIoError::Unsafe(format!(
            "{} is not under {}",
            path.display(),
            root.display()
        )));
    };
    let mut current: PathBuf = root.to_path_buf();
    for part in below {
        current.push(part);
        if is_link(&current) {
            return Err(SafeIoError::Unsafe(format!(
                "{} is a symlink",
                current.display()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn symlink(link: &Path, target: &Path) -> bool {
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(target, link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(target, link);
        made.is_ok()
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn test_update_does_not_follow_a_planted_temp_symlink() {
        // The temporary name is random and created with `O_EXCL`: a planted `.name.tmp` link is never touched.
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim.txt");
        fs::write(&victim, "precious").unwrap();
        let target = dir.path().join("m.md");
        fs::write(&target, "old").unwrap();
        symlink(&dir.path().join(".m.md.tmp"), &victim);
        replace_file(&target, b"changed", None).unwrap();
        assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
        assert_eq!(fs::read_to_string(&target).unwrap(), "changed");
    }

    #[test]
    fn test_replace_file_replaces_a_symlinked_target_not_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim.txt");
        fs::write(&victim, "precious").unwrap();
        let target = dir.path().join("h.md");
        if !symlink(&target, &victim) {
            return;
        }
        replace_file(&target, b"new", None).unwrap();
        assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
        assert!(!is_link(&target));
        assert_eq!(fs::read(&target).unwrap(), b"new");
        #[cfg(unix)]
        assert_eq!(mode_of(&target), 0o666 & !modes::umask());
    }

    #[cfg(unix)]
    #[test]
    fn test_replace_file_keeps_the_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.md");
        fs::write(&file, "x").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        replace_file(&file, b"y", None).unwrap();
        assert_eq!(mode_of(&file), 0o644);
        replace_file(&file, b"z", Some(0o600)).unwrap();
        assert_eq!(mode_of(&file), 0o600);
    }

    #[test]
    fn test_replace_file_leaves_no_temporary_file_behind() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.md");
        replace_file(&file, b"x", None).unwrap();
        replace_file(&file, b"y", None).unwrap();
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["a.md"]);
        // an unwritable folder fails and leaves nothing either
        let missing = dir.path().join("none").join("b.md");
        assert!(replace_file(&missing, b"x", None).is_err());
    }

    #[test]
    fn test_append_text_creates_a_new_file_with_the_default_mode_and_appends() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log.txt");
        append_text(&log, "a\n").unwrap();
        append_text(&log, "b").unwrap();
        assert_eq!(fs::read_to_string(&log).unwrap(), "a\nb");
        #[cfg(unix)]
        assert_eq!(mode_of(&log), 0o644 & !modes::umask());
    }

    #[test]
    fn test_append_text_refuses_a_symlink_target_and_a_dangling_one() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim.txt");
        fs::write(&victim, "precious").unwrap();
        for (link, target) in [
            ("live", victim.clone()),
            ("dangling", dir.path().join("absent")),
        ] {
            if !symlink(&dir.path().join(link), &target) {
                return;
            }
            assert!(append_text(&dir.path().join(link), "x").is_err());
        }
        assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
        assert!(!dir.path().join("absent").exists());
    }

    #[test]
    fn test_refuse_symlink_chain_outside_root_raises_unsafe_path() {
        let dir = tempfile::tempdir().unwrap();
        let error = refuse_symlink_chain(&dir.path().join("a"), &dir.path().join("b").join("c"));
        assert!(matches!(error, Err(SafeIoError::Unsafe(_))));
    }

    #[test]
    fn test_refuse_symlink_chain_names_a_link_root_or_component() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        fs::create_dir_all(real.join("sub")).unwrap();
        assert!(refuse_symlink_chain(&real, &real.join("sub").join("f")).is_ok());
        let link = dir.path().join("link");
        if cfg!(windows) {
            return; // a directory link needs `symlink_dir`; the file cases above cover the check
        }
        assert!(symlink(&link, &real));
        assert!(refuse_symlink_chain(&link, &link.join("f")).is_err());
        symlink(&real.join("inner"), &real.join("sub"));
        assert!(refuse_symlink_chain(&real, &real.join("inner").join("f")).is_err());
    }

    #[test]
    fn test_read_bounded_limits_and_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, b"12345").unwrap();
        assert_eq!(read_bounded(&file, 5, false).unwrap(), b"12345");
        assert!(matches!(
            read_bounded(&file, 4, false),
            Err(SafeIoError::TooLarge(_))
        ));
        assert!(matches!(
            read_bounded(dir.path(), 4, false),
            Err(SafeIoError::Unsafe(_) | SafeIoError::Io(_))
        ));
        let missing = read_bounded(&dir.path().join("none"), 4, false);
        assert!(matches!(missing, Err(SafeIoError::Io(e)) if e.kind() == io::ErrorKind::NotFound));
        let link = dir.path().join("link");
        if symlink(&link, &file) {
            assert!(matches!(
                read_bounded(&link, 9, false),
                Err(SafeIoError::Unsafe(_))
            ));
            assert_eq!(read_bounded(&link, 9, true).unwrap(), b"12345");
        }
    }

    #[test]
    fn test_read_text_bounded_maps_each_failure_to_python_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "ab").unwrap();
        assert_eq!(read_text_bounded(&file, 5, false).unwrap(), "ab");
        let big = read_text_bounded(&file, 1, false).unwrap_err();
        assert_eq!(
            big.text(),
            "FileTooLargeError: larger than 1024 KiB, not read"
        );
        // Windows refuses to open a folder at all (access denied), so only POSIX reaches the regular-file check.
        #[cfg(unix)]
        {
            let place = dir.path().display();
            let not_file = read_text_bounded(dir.path(), 9, false).unwrap_err();
            assert_eq!(
                not_file.text(),
                format!("UnsafePathError: {place} is not a regular file")
            );
        }
        let missing = dir.path().join("none");
        let gone = read_text_bounded(&missing, 9, false).unwrap_err();
        assert_eq!(
            gone.text(),
            format!(
                "FileNotFoundError: [Errno 2] No such file or directory: '{}'",
                missing.display()
            )
        );
        fs::write(&file, b"\xff").unwrap();
        let bad = read_text_bounded(&file, 9, false).unwrap_err();
        assert_eq!(
            bad.text(),
            "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xff in position 0: invalid start byte"
        );
        let link = dir.path().join("link");
        if symlink(&link, &file) {
            let refused = read_text_bounded(&link, 9, false).unwrap_err();
            assert_eq!(
                refused.text(),
                format!("UnsafePathError: {} is a symlink", link.display())
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn test_read_bounded_refuses_a_fifo_without_hanging() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        assert!(matches!(
            read_bounded(&fifo, 9, false),
            Err(SafeIoError::Unsafe(_))
        ));
    }

    #[test]
    fn test_read_tail_returns_whole_lines_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("log");
        fs::write(&file, "one\ntwo\nthree\n").unwrap();
        assert_eq!(read_tail(&file, 100).unwrap(), b"one\ntwo\nthree\n");
        assert_eq!(read_tail(&file, 9).unwrap(), b"three\n"); // the cut falls inside "two": its partial line goes
        assert_eq!(read_tail(&file, 6).unwrap(), b"three\n"); // the cut falls on the newline before it
        assert_eq!(read_tail(&file, 5).unwrap(), b""); // no whole line fits
    }
}
