//! File modes and owner checks that differ between Unix and Windows (`platform/modes.py`).
//!
//! Unix: `chmod_file` is `fchmod`, `umask` reads the process mask and `owned_by_me` compares the owner with the
//! user id. Windows: there are no POSIX bits and no umask, so `chmod_file` does nothing (privacy comes from the
//! ACL of the per-user profile folder), `umask` answers the usual 0o022, `has_mode` is true and `owned_by_me` is
//! true.

use super::WINDOWS;
use std::fs::{File, Metadata};
use std::io;
use std::path::Path;

const WINDOWS_UMASK: u32 = 0o022;

/// `modes.chmod_fd`: set the permission bits of the open file; nothing on Windows.
///
/// # Errors
/// The `fchmod` error (Unix).
pub fn chmod_file(file: &File, mode: u32) -> io::Result<()> {
    chmod_file_for(WINDOWS, file, mode)
}

#[cfg_attr(
    not(unix),
    allow(clippy::unnecessary_wraps, reason = "only the Unix body can fail")
)]
fn chmod_file_for(windows: bool, file: &File, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    if !windows {
        use std::os::unix::fs::PermissionsExt;
        return file.set_permissions(std::fs::Permissions::from_mode(mode));
    }
    let _ = (windows, file, mode);
    Ok(())
}

/// `modes.umask`: the process mask without changing it (Unix), or 0o022 (Windows).
#[must_use]
pub fn umask() -> u32 {
    umask_for(WINDOWS)
}

fn umask_for(windows: bool) -> u32 {
    #[cfg(unix)]
    if !windows {
        return unix_umask();
    }
    let _ = windows;
    WINDOWS_UMASK
}

/// Reading the mask by setting it to 0 and back would let a file another thread creates in between get mode
/// 0666 (and two readers at once could leave 0 behind). So: Linux reads `Umask:` from `/proc/self/status`
/// (4.7+) without touching it; elsewhere, or when that is unreadable, the mask is read once and cached. The
/// engine never changes its own mask, so the cached value stays right.
#[cfg(unix)]
fn unix_umask() -> u32 {
    static CACHED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    #[cfg(target_os = "linux")]
    if let Some(mask) = std::fs::read_to_string("/proc/self/status")
        .ok()
        .as_deref()
        .and_then(umask_from_status)
    {
        return mask;
    }
    *CACHED.get_or_init(|| {
        use rustix::fs::Mode;
        let mask = rustix::process::umask(Mode::empty());
        rustix::process::umask(mask);
        #[allow(
            clippy::cast_lossless,
            reason = "`u16` on macOS, `u32` elsewhere: only the former fires"
        )]
        let bits = mask.bits() as u32;
        bits
    })
}

/// The `Umask:` line of `/proc/<pid>/status` (octal).
#[cfg(target_os = "linux")]
fn umask_from_status(status: &str) -> Option<u32> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("Umask:"))?;
    u32::from_str_radix(line.trim(), 8).ok()
}

/// `modes.has_mode`: the permission bits of `path` equal `mode`; always true on Windows.
///
/// # Errors
/// The `stat` error.
pub fn has_mode(path: &Path, mode: u32) -> io::Result<bool> {
    has_mode_for(WINDOWS, path, mode)
}

#[cfg_attr(
    not(unix),
    allow(clippy::unnecessary_wraps, reason = "only the Unix body can fail")
)]
fn has_mode_for(windows: bool, path: &Path, mode: u32) -> io::Result<bool> {
    #[cfg(unix)]
    if !windows {
        use std::os::unix::fs::PermissionsExt;
        return Ok(path.metadata()?.permissions().mode() & 0o777 == mode);
    }
    let _ = (windows, path, mode);
    Ok(true)
}

/// `modes.owned_by_me`: `info` belongs to the current user; always true on Windows.
#[must_use]
pub fn owned_by_me(info: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        owned_by(false, info.uid(), rustix::process::getuid().as_raw())
    }
    #[cfg(not(unix))]
    {
        let _ = info;
        owned_by(true, 0, 0)
    }
}

/// The comparison `owned_by_me` makes, with the system and both ids given.
#[must_use]
pub fn owned_by(windows: bool, owner: u32, me: u32) -> bool {
    windows || owner == me
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn test_chmod_fd_sets_the_mode_of_the_open_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let file = File::create(&path).unwrap();
        chmod_file(&file, 0o600).unwrap();
        assert_eq!(
            path.metadata().unwrap().permissions().mode() & 0o7777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_umask_reads_the_mask_and_leaves_it_unchanged() {
        let first = umask();
        assert_eq!(umask(), first);
        assert_eq!(first & !0o777, 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_umask_is_read_from_the_status_file_without_touching_it() {
        assert_eq!(
            umask_from_status("Name:\tx\nUmask:\t0027\nState:\tR\n"),
            Some(0o027)
        );
        assert_eq!(umask_from_status("Name:\tx\n"), None);
        // the live value agrees with the kernel's own account of it
        let status = std::fs::read_to_string("/proc/self/status");
        if let Some(mask) = status.ok().as_deref().and_then(umask_from_status) {
            assert_eq!(umask(), mask);
        }
    }

    #[test]
    fn test_owned_by_me_compares_the_user_id() {
        assert!(owned_by(false, 1000, 1000));
        assert!(!owned_by(false, 1001, 1000));
    }

    #[cfg(unix)]
    #[test]
    fn test_owned_by_me_is_true_for_a_file_just_made() {
        let dir = tempfile::tempdir().unwrap();
        assert!(owned_by_me(&dir.path().metadata().unwrap()));
    }

    #[test]
    fn test_windows_chmod_fd_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = File::create(dir.path().join("f")).unwrap();
        let before = file.metadata().unwrap().permissions();
        chmod_file_for(true, &file, 0o000).unwrap();
        assert_eq!(file.metadata().unwrap().permissions(), before);
    }

    #[test]
    fn test_windows_umask_is_the_usual_022() {
        assert_eq!(umask_for(true), 0o022);
    }

    #[test]
    fn test_windows_owner_is_never_checked() {
        assert!(owned_by(true, 12345, 1));
    }

    #[cfg(unix)]
    #[test]
    fn test_has_mode_compares_the_permission_bits() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        std::fs::write(&path, "").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(has_mode(&path, 0o640).unwrap());
        assert!(!has_mode(&path, 0o600).unwrap());
    }

    #[test]
    fn test_windows_has_mode_is_always_true() {
        let dir = tempfile::tempdir().unwrap();
        assert!(has_mode_for(true, dir.path(), 0o000).unwrap());
    }
}
