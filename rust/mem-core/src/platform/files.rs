//! File opens and replaces that differ between Unix and Windows (`platform/files.py`).
//!
//! Unix: `O_NOFOLLOW` refuses a symlink and `O_NONBLOCK` keeps a FIFO from hanging an open, both in the kernel.
//! Windows has neither, and no FIFOs on the filesystem. Where Python compares `(st_dev, st_ino)` of `lstat` and
//! the opened handle to close the race, Rust opens with `FILE_FLAG_OPEN_REPARSE_POINT`: the handle is the link
//! itself, so its own metadata says whether it is a symlink or junction (the only reparse tags std calls links;
//! `OneDrive` placeholders stay readable, ADR 0059 amendment A6), with no gap between check and open. `O_TRUNC`
//! waits until that check passed, as in Python.
//!
//! Known limit, same as Python: `O_NOFOLLOW` (and the Windows check) guard only the last path component. A
//! symlinked parent folder is followed by the open; callers that must refuse one call
//! `safe_io::refuse_symlink_chain(root, path)` first, as `core/safe_io.py` callers do. Python has no `openat`
//! scheme either, so there is none here.
//!
//! A refused link is an `io::Error` for which `is_link_refusal` is true (`ELOOP` on Unix, as `O_NOFOLLOW` gives),
//! so callers map one error on both systems.
//!
//! `replace` retries a bounded number of times on Windows, where a file held open by another process (an
//! antivirus scan, an indexer) makes the rename fail with `PermissionDenied` for a moment.

use super::WINDOWS;
use crate::config::Env;
use crate::files::{LinkRefused, Win32Error};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// `files._RETRIES`.
pub const RETRIES: u32 = 5;
/// `files._RETRY_DELAY`.
pub const RETRY_DELAY: Duration = Duration::from_millis(50);

/// What an open asks for: the `os.open` flags of Python callers.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the `os.open` flags, one per bit"
)]
pub struct OpenFlags {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub create: bool,
    pub truncate: bool,
    /// The mode of a file this open creates (Unix; ignored on Windows).
    pub mode: u32,
}

impl OpenFlags {
    /// `O_RDONLY`.
    pub const READ: Self = Self {
        read: true,
        write: false,
        append: false,
        create: false,
        truncate: false,
        mode: 0o666,
    };
    /// `O_RDWR | O_CREAT` (the lock file).
    pub const READ_WRITE_CREATE: Self = Self {
        read: true,
        write: true,
        create: true,
        ..Self::READ
    };
    /// `O_WRONLY | O_APPEND | O_CREAT` (a log).
    pub const APPEND_CREATE: Self = Self {
        read: false,
        write: false,
        append: true,
        create: true,
        ..Self::READ
    };

    #[must_use]
    pub const fn with_mode(self, mode: u32) -> Self {
        Self { mode, ..self }
    }
}

/// `files._link_error`: the refusal of a link (`OSError(ELOOP)` in Python).
#[must_use]
pub fn link_error(path: &Path) -> io::Error {
    #[cfg(unix)]
    {
        let _ = path;
        io::Error::from_raw_os_error(rustix::io::Errno::LOOP.raw_os_error())
    }
    #[cfg(not(unix))]
    {
        io::Error::other(LinkRefused(path.display().to_string()))
    }
}

/// Whether every supported Python's `Path.exists()` reads this stat error as "does not exist": pathlib's
/// `_ignore_error` on 3.12–3.13 (`ENOENT`, `ENOTDIR`, `EBADF`, `ELOOP`; on Windows also `ERROR_NOT_READY`,
/// `ERROR_INVALID_NAME`, `ERROR_CANT_RESOLVE_FILENAME`), which 3.14's `os.path.exists` (false on any error) also
/// reads so. Any other error raises on 3.12–3.13 and is false on 3.14: the caller hands it over.
#[must_use]
pub fn exists_reads_false(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) {
        return true;
    }
    #[cfg(unix)]
    {
        let raw = error.raw_os_error();
        raw == Some(rustix::io::Errno::BADF.raw_os_error())
            || raw == Some(rustix::io::Errno::LOOP.raw_os_error())
    }
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(21 | 123 | 1921))
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

/// `error.errno == ELOOP`: the error is a refused link, whichever system made it.
#[must_use]
pub fn is_link_refusal(error: &io::Error) -> bool {
    #[cfg(unix)]
    if error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) {
        return true;
    }
    error
        .get_ref()
        .is_some_and(|inner| inner.downcast_ref::<LinkRefused>().is_some())
}

/// `files.is_remote_or_device_path`: on Windows, a UNC path (`\\server\share`) or a device path (`\\?\`, `\\.\`,
/// `\??\` prefix); `/` counts as `\` first, as Windows reads it. False on Unix, where a leading `//` is local.
#[must_use]
pub fn is_remote_or_device_path(value: &str) -> bool {
    is_remote_or_device_path_for(WINDOWS, value)
}

#[must_use]
pub fn is_remote_or_device_path_for(windows: bool, value: &str) -> bool {
    windows && {
        let normal = value.replace('/', "\\");
        normal.starts_with("\\\\") || normal.starts_with("\\??\\")
    }
}

fn options(flags: OpenFlags, follow_symlinks: bool, nonblock: bool) -> OpenOptions {
    let mut opts = OpenOptions::new();
    opts.read(flags.read)
        .write(flags.write)
        .append(flags.append)
        .create(flags.create);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        let mut raw = OFlags::empty();
        raw.set(OFlags::NONBLOCK, nonblock);
        raw.set(OFlags::NOFOLLOW, !follow_symlinks);
        opts.mode(flags.mode).custom_flags(raw.bits().cast_signed());
        opts.truncate(flags.truncate);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let _ = nonblock; // no FIFOs on the filesystem
        if !follow_symlinks {
            opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        } // truncating waits until the opened file is known not to be a link
    }
    opts
}

fn open(path: &Path, flags: OpenFlags, follow_symlinks: bool, nonblock: bool) -> io::Result<File> {
    #[cfg(windows)]
    if !follow_symlinks && crate::files::is_link(path) {
        // Python's `lstat` first: also catches a junction, which cannot be opened as a file at all
        return Err(link_error(path));
    }
    let file = options(flags, follow_symlinks, nonblock).open(path)?;
    #[cfg(windows)]
    {
        if !follow_symlinks && file.metadata()?.file_type().is_symlink() {
            return Err(link_error(path));
        }
        if flags.truncate {
            file.set_len(0)?;
        }
    }
    Ok(file)
}

/// `os.access(path, os.W_OK)`: whether the process may write to `path` (on Windows, whether its read-only attribute is
/// clear; a folder always may be).
#[must_use]
pub fn can_write(path: &Path) -> bool {
    #[cfg(unix)]
    {
        rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok()
    }
    #[cfg(windows)]
    {
        path.metadata()
            .is_ok_and(|meta| meta.is_dir() || !meta.permissions().readonly())
    }
}

/// `os.access(path, os.R_OK | os.X_OK)`: whether the process may list and enter the folder `path` (on Windows `access`
/// checks only that the path exists).
#[must_use]
pub fn can_read_and_enter(path: &Path) -> bool {
    #[cfg(unix)]
    {
        rustix::fs::access(
            path,
            rustix::fs::Access::READ_OK | rustix::fs::Access::EXEC_OK,
        )
        .is_ok()
    }
    #[cfg(windows)]
    {
        path.metadata().is_ok()
    }
}

/// `files.open_read`: a read-only handle that never blocks on a FIFO (Unix) and, unless `follow_symlinks`, never
/// opens through a symlink (`is_link_refusal`). A missing file is `NotFound`.
///
/// # Errors
/// The open error.
pub fn open_read(path: &Path, follow_symlinks: bool) -> io::Result<File> {
    open(path, OpenFlags::READ, follow_symlinks, true)
}

/// `files.open_nofollow`: an open that is a refused link (`is_link_refusal`) instead of opening through a symlink.
///
/// # Errors
/// The open error.
pub fn open_nofollow(path: &Path, flags: OpenFlags) -> io::Result<File> {
    open(path, flags, false, false)
}

/// `tempfile.gettempdir()`: the first of `TMPDIR`, `TEMP` and `TMP` that is a folder this user can write, else the
/// system's temporary folder.
#[must_use]
pub fn temp_folder(env: &Env) -> PathBuf {
    let system = || {
        if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        }
    };
    ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(|name| env.get(name))
        .map(|named| std::path::absolute(named).unwrap_or_else(|_| named.into()))
        .find(|folder| folder.is_dir() && can_write(folder))
        .unwrap_or_else(system)
}

/// `jobs.private_dir`: create `path` with every missing parent at mode 0700 (the umask would give 0755). Like
/// Python's it checks neither owner nor mode of a folder that already exists: the state folder is private by the
/// ACL of the user profile (Windows) or by the 0700 it is created with.
///
/// # Errors
/// The first `mkdir` or `chmod` error.
pub fn private_dir(path: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut current = path;
    while !current.exists() {
        missing.push(current);
        match current.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => current = parent,
            _ => break,
        }
    }
    for folder in missing.into_iter().rev() {
        #[cfg_attr(
            not(unix),
            allow(unused_mut, reason = "only the Unix body mutates the builder")
        )]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(folder) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// `Path.mkdir(mode=0o700, exist_ok=True)` (`parents` too when asked): a folder that exists is no error.
///
/// # Errors
/// The `mkdir` error.
pub fn mkdir_private(path: &Path, parents: bool) -> io::Result<()> {
    #[cfg_attr(
        not(unix),
        allow(unused_mut, reason = "only the Unix body sets the mode")
    )]
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(parents);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        other => other,
    }
}

/// `Path.mkdir(mode=0o700)` for a folder that must be new: one that exists is an error, never reused.
///
/// # Errors
/// The `mkdir` error, `AlreadyExists` included.
pub fn mkdir_private_new(path: &Path) -> io::Result<()> {
    #[cfg_attr(
        not(unix),
        allow(unused_mut, reason = "only the Unix body sets the mode")
    )]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// `Path.symlink_to(target)` for a file: the link `link` naming `target`.
///
/// # Errors
/// The link error (Windows refuses it without the privilege).
pub fn symlink_file(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(target, link);
    made
}

/// `files.relpath`: `os.path.relpath(path, start)`, lexical like Python's; the absolute path of `path` when they
/// are on different drives (Windows).
///
/// # Errors
/// An empty `path` (`os.path.relpath`'s "no path specified"), or no current folder to make a path absolute.
pub fn relpath(path: &Path, start: &Path) -> io::Result<PathBuf> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no path specified",
        ));
    }
    let target = normalize(path)?;
    let origin = normalize(if start.as_os_str().is_empty() {
        Path::new(".")
    } else {
        start
    })?;
    let mut target_parts = target.components().peekable();
    let mut origin_parts = origin.components().peekable();
    if target_parts.peek() != origin_parts.peek() {
        return Ok(target); // another drive, or another root
    }
    while target_parts.peek().is_some() && target_parts.peek() == origin_parts.peek() {
        target_parts.next();
        origin_parts.next();
    }
    let mut out = PathBuf::new();
    for _ in origin_parts {
        out.push("..");
    }
    out.extend(target_parts);
    Ok(if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    })
}

/// `os.path.abspath`: absolute and lexically cleaned (`.` and `..` resolved without touching the disk).
///
/// # Errors
/// No current folder to make a relative path absolute.
pub fn normalize(path: &Path) -> io::Result<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_)) | None
                ) {
                    out.pop();
                }
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

/// `os.path.normpath`: lexically cleaned, a relative path staying relative (a leading `..` is kept, an empty
/// result is `.`); an absolute path loses the `..` above its root.
#[must_use]
pub fn normpath(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(".."),
            },
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// `files.replace`: `os.replace`; on Windows retried up to `RETRIES` times, `RETRY_DELAY` apart, while
/// `PermissionDenied` says the target is held.
///
/// # Errors
/// The rename error.
pub fn replace(src: &Path, dst: &Path) -> io::Result<()> {
    replace_with(
        WINDOWS,
        RETRY_DELAY,
        |from, to| std::fs::rename(from, to),
        src,
        dst,
    )
    .map_err(|error| {
        if WINDOWS {
            Win32Error::wrap(error)
        } else {
            error
        }
    })
}

/// `replace` with the system, the pause and the rename given (the Python tests fake all three).
///
/// # Errors
/// The last rename error.
pub fn replace_with(
    windows: bool,
    delay: Duration,
    mut rename: impl FnMut(&Path, &Path) -> io::Result<()>,
    src: &Path,
    dst: &Path,
) -> io::Result<()> {
    let tries = if windows { RETRIES } else { 1 };
    for attempt in 1..=tries {
        match rename(src, dst) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && attempt < tries => {
                std::thread::sleep(delay);
            }
            other => return other,
        }
    }
    unreachable!("the loop returns on its last try")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::is_link;
    use std::io::{Read, Write};

    #[test]
    fn exists_reads_false_only_for_the_errors_every_python_ignores() {
        let missing = io::Error::from(io::ErrorKind::NotFound);
        assert!(exists_reads_false(&missing));
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert!(!exists_reads_false(&denied));
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            let looped = dir.path().join("loop");
            std::os::unix::fs::symlink(&looped, &looped).unwrap();
            let error = std::fs::metadata(&looped).unwrap_err();
            assert!(exists_reads_false(&error), "{error}");
        }
        #[cfg(windows)]
        assert!(exists_reads_false(&io::Error::from_raw_os_error(123)));
    }

    #[test]
    fn normpath_keeps_a_relative_path_relative_like_python() {
        let cases = [
            ("a/b/../../../x", "../x"),
            ("../../a/./b//c", "../../a/b/c"),
            ("a/..", "."),
            ("", "."),
        ];
        for (given, want) in cases {
            assert_eq!(normpath(Path::new(given)), Path::new(want), "{given}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn normpath_drops_a_parent_above_the_root() {
        assert_eq!(normpath(Path::new("/../a/../b")), Path::new("/b"));
    }

    fn denied() -> io::Error {
        io::Error::from(io::ErrorKind::PermissionDenied)
    }

    fn symlink(link: &Path, target: &Path) -> bool {
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(target, link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(target, link);
        made.is_ok() // a Windows runner may not be allowed to create symlinks
    }

    #[test]
    fn test_a_regular_file_opens() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("f.txt");
        std::fs::write(&target, b"data").unwrap();
        let mut text = String::new();
        open_read(&target, false)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "data");
    }

    #[test]
    fn test_a_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("f.txt");
        std::fs::write(&target, b"data").unwrap();
        let link = dir.path().join("link");
        if !symlink(&link, &target) {
            return;
        }
        assert!(is_link_refusal(&open_read(&link, false).unwrap_err()));
        let refused = open_nofollow(&link, OpenFlags::READ_WRITE_CREATE.with_mode(0o600));
        assert!(is_link_refusal(&refused.unwrap_err()));
        assert!(is_link(&link));
        assert!(
            open_read(&link, true).is_ok(),
            "follow_symlinks reads through it"
        );
    }

    #[cfg(windows)]
    #[test]
    fn test_a_junction_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("real");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("f.txt"), b"data").unwrap();
        let link = dir.path().join("junction");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&folder)
            .output()
            .unwrap();
        assert!(made.status.success(), "mklink /J failed");
        assert!(is_link(&link));
        assert!(is_link_refusal(&open_read(&link, false).unwrap_err()));
    }

    #[cfg(windows)]
    #[test]
    fn test_replace_retries_while_the_target_is_held_open() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(&dst, b"old").unwrap();
        // share_mode(0): no sharing at all, so a replace over it fails until the handle closes
        let held = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&dst)
            .unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            drop(held);
        });
        let result = replace(&src, &dst);
        releaser.join().unwrap();
        result.unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"new");
    }

    #[test]
    fn test_replace_retries_a_permission_error_then_succeeds() {
        let mut calls = 0;
        replace_with(
            true,
            Duration::ZERO,
            |_, _| {
                calls += 1;
                if calls < 3 { Err(denied()) } else { Ok(()) }
            },
            Path::new("a"),
            Path::new("b"),
        )
        .unwrap();
        assert_eq!(calls, 3);
    }

    #[test]
    fn test_replace_gives_up_after_the_bound_and_posix_never_retries() {
        let mut calls = 0;
        let mut always = |_: &Path, _: &Path| {
            calls += 1;
            Err(denied())
        };
        let windows = replace_with(
            true,
            Duration::ZERO,
            &mut always,
            Path::new("a"),
            Path::new("b"),
        );
        assert_eq!(windows.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(calls, RETRIES);
        calls = 0;
        let mut always = |_: &Path, _: &Path| {
            calls += 1;
            Err(denied())
        };
        assert!(
            replace_with(
                false,
                Duration::ZERO,
                &mut always,
                Path::new("a"),
                Path::new("b")
            )
            .is_err()
        );
        assert_eq!(calls, 1);
    }

    #[test]
    fn test_private_dir_creates_every_missing_parent_private() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a").join("b").join("c");
        private_dir(&deep).unwrap();
        private_dir(&deep).unwrap(); // existing: nothing to do
        assert!(deep.is_dir());
        #[cfg(unix)]
        for folder in [
            deep.as_path(),
            deep.parent().unwrap(),
            deep.parent().unwrap().parent().unwrap(),
        ] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                folder.metadata().unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        let file = dir.path().join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(private_dir(&file.join("sub")).is_err());
    }

    #[test]
    fn test_relpath_is_relative_on_one_drive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a").join("b");
        assert_eq!(
            relpath(&path, dir.path()).unwrap(),
            Path::new("a").join("b")
        );
        assert_eq!(
            relpath(dir.path(), &path).unwrap(),
            Path::new("..").join("..")
        );
        assert_eq!(relpath(dir.path(), dir.path()).unwrap(), Path::new("."));
        assert!(relpath(Path::new(""), dir.path()).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn test_relpath_gives_the_absolute_path_when_the_drives_differ() {
        assert_eq!(
            relpath(Path::new(r"C:\x\y"), Path::new(r"D:\z")).unwrap(),
            Path::new(r"C:\x\y")
        );
    }

    #[test]
    fn test_o_trunc_truncates_only_after_the_opened_file_is_the_one_lstat_saw() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("f.txt");
        std::fs::write(&target, b"old content").unwrap();
        let flags = OpenFlags {
            write: true,
            create: true,
            truncate: true,
            ..OpenFlags::READ
        };
        open_nofollow(&target, flags.with_mode(0o600)).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"");
    }

    #[test]
    fn test_a_link_in_place_of_an_o_trunc_open_keeps_its_target_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim.txt");
        std::fs::write(&victim, b"precious").unwrap();
        let path = dir.path().join("f.txt");
        if !symlink(&path, &victim) {
            return;
        }
        let flags = OpenFlags {
            write: true,
            truncate: true,
            ..OpenFlags::READ
        };
        assert!(is_link_refusal(&open_nofollow(&path, flags).unwrap_err()));
        assert_eq!(std::fs::read(&victim).unwrap(), b"precious");
    }

    #[test]
    fn test_a_dangling_link_is_never_created_through() {
        let dir = tempfile::tempdir().unwrap();
        let absent = dir.path().join("absent");
        let path = dir.path().join("f.txt");
        if !symlink(&path, &absent) {
            return;
        }
        let flags = OpenFlags {
            write: true,
            create: true,
            truncate: true,
            ..OpenFlags::READ
        };
        assert!(is_link_refusal(&open_nofollow(&path, flags).unwrap_err()));
        assert!(!absent.exists());
    }

    #[test]
    fn test_a_missing_file_without_o_creat_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let flags = OpenFlags {
            write: true,
            ..OpenFlags::READ
        };
        let none = dir.path().join("none");
        assert_eq!(
            open_nofollow(&none, flags).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            open_read(&none, false).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn test_a_created_file_can_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new");
        let mut file = open_nofollow(&path, OpenFlags::READ_WRITE_CREATE).unwrap();
        file.write_all(b"x").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"x");
    }

    #[test]
    fn test_unc_and_device_paths_are_refused_on_windows_only() {
        let cases = [
            (r"\\server\share\x", true, true),
            (r"\\?\C:\x", true, true),
            (r"\\.\pipe\x", true, true),
            ("//server/share", true, true),
            (r"/\srv\share", true, true),
            (r"\/srv\share", true, true),
            ("//srv", true, true),
            (r"\??\UNC\srv\share", true, true),
            ("/??/UNC/srv", true, true),
            (r"C:\Users\u", true, false),
            (r"relative\dir", true, false),
            ("/home/u", true, false),
            ("//server/share", false, false), // Unix: a leading `//` is a local path
        ];
        for (value, windows, refused) in cases {
            assert_eq!(
                is_remote_or_device_path_for(windows, value),
                refused,
                "{value}"
            );
        }
    }
}
