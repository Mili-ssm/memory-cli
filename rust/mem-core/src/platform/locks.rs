//! File locks on every supported system (`platform/locks.py`): `flock` on Unix, `LockFileEx` on Windows, both
//! through `std::fs::File` locks (stable since Rust 1.89), so no lock crate (the plan named `fs4`, which std
//! replaced) and no `unsafe`.
//!
//! One API for every lock of the engine: a lock is an open `File`, taken without blocking and held until
//! `release`. A lock held by another handle, in this process or another, is an error of kind `WouldBlock`, as
//! `flock(LOCK_NB)` gives. The OS frees a lock when its holder process dies. std locks one byte at offset 0 on
//! Windows with `LOCKFILE_FAIL_IMMEDIATELY`, and unlocks explicitly before closing (amendment A8).

use super::files::{self, OpenFlags};
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

/// `locks.open_lock`: open `path` read-write, creating it with `mode` when missing: the handle to pass to
/// `try_lock`. A symlink at `path` is refused (`files::is_link_refusal`), never followed.
///
/// # Errors
/// The open error.
pub fn open_lock(path: &Path, mode: u32) -> io::Result<File> {
    files::open_nofollow(path, OpenFlags::READ_WRITE_CREATE.with_mode(mode))
}

/// `locks.try_lock`: take the lock on `file` without waiting, exclusive unless `shared`.
///
/// # Errors
/// `WouldBlock` when another handle holds a conflicting lock; any other error is a failure to lock.
pub fn try_lock(file: &File, shared: bool) -> io::Result<()> {
    let taken = if shared {
        file.try_lock_shared()
    } else {
        file.try_lock()
    };
    match taken {
        Ok(()) => Ok(()),
        Err(TryLockError::WouldBlock) => Err(io::ErrorKind::WouldBlock.into()),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// `locks.release`: unlock and close `file`; also the way to drop a handle that never got the lock.
#[allow(clippy::needless_pass_by_value)] // consuming it is the point: the handle is closed
pub fn release(file: File) {
    let _ = file.unlock(); // an unheld region only fails
}

/// `locks.is_held`: true while another handle holds an exclusive lock on the file at `path`. Reads only: no file
/// is made; any doubt (missing file, no permission, another error) answers false.
#[must_use]
pub fn is_held(path: &Path) -> bool {
    let Ok(file) = OpenOptions::new().read(true).write(true).open(path) else {
        return false;
    };
    let busy = matches!(file.try_lock(), Err(TryLockError::WouldBlock));
    release(file);
    busy
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    fn path() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.lock");
        (dir, path)
    }

    fn held(path: &Path) -> File {
        let file = open_lock(path, 0o600).unwrap();
        try_lock(&file, false).unwrap();
        file
    }

    fn would_block(result: io::Result<()>) -> bool {
        result.is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock)
    }

    #[test]
    fn test_a_second_handle_in_the_same_process_conflicts() {
        let (_dir, path) = path();
        let first = held(&path);
        let second = open_lock(&path, 0o600).unwrap();
        assert!(would_block(try_lock(&second, false)));
        release(first);
        try_lock(&second, false).unwrap(); // free once the holder released it
        release(second);
    }

    #[test]
    fn test_shared_locks_coexist_on_read_only_handles_and_block_an_exclusive_one() {
        let (_dir, path) = path();
        release(open_lock(&path, 0o600).unwrap()); // creates the file
        let one = File::open(&path).unwrap();
        let two = File::open(&path).unwrap();
        let third = open_lock(&path, 0o600).unwrap();
        try_lock(&one, true).unwrap();
        try_lock(&two, true).unwrap();
        assert!(would_block(try_lock(&third, false)));
        for file in [one, two, third] {
            release(file);
        }
    }

    #[test]
    fn test_is_held_reports_a_holder_and_not_a_free_or_missing_file() {
        let (_dir, path) = path();
        assert!(!is_held(&path)); // missing: no file is made
        assert!(!path.exists());
        let file = held(&path);
        assert!(is_held(&path));
        release(file);
        assert!(!is_held(&path));
    }

    /// The helper process is this test binary asked to run one test that holds the lock until stdin closes.
    #[test]
    fn locks_helper_hold_until_stdin_closes() {
        let Some(path) = std::env::var_os("MEM_TEST_LOCK_HOLD") else {
            return; // a normal run: nothing to do
        };
        let file = held(Path::new(&path));
        println!("held");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        drop(file);
    }

    #[test]
    fn test_a_lock_is_free_after_its_holder_process_dies() {
        use std::io::{BufRead, BufReader};
        let (_dir, path) = path();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::locks::tests::locks_helper_hold_until_stdin_closes",
                "--nocapture",
            ])
            .env("MEM_TEST_LOCK_HOLD", &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap().trim() == "held"));
        assert!(is_held(&path));
        child.kill().unwrap();
        child.wait().unwrap();
        // Windows frees a dead process's locks "depending on available system resources" (LockFileEx docs): the
        // exit can precede the unlock by a moment on a loaded runner, so wait for it, bounded.
        let file = open_lock(&path, 0o600).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while try_lock(&file, false).is_err() {
            assert!(
                Instant::now() < deadline,
                "the dead process's lock was never freed"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        release(file);
    }

    #[cfg(unix)]
    #[test]
    fn test_a_new_lock_file_is_private_on_posix() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, path) = path();
        release(open_lock(&path, 0o600).unwrap());
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn test_a_lock_file_that_is_a_symlink_is_refused_and_its_target_left_alone() {
        let (dir, path) = path();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, "keep").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(&victim, &path).is_err() {
            return; // this runner may not create symlinks
        }
        let refused = open_lock(&path, 0o600).unwrap_err();
        assert!(files::is_link_refusal(&refused));
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    }
}
