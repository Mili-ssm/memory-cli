//! File locks on every supported system (`platform/locks.py`): `flock` on Unix, `LockFileEx` on Windows, both
//! through `std::fs::File` locks (stable since Rust 1.89), so no lock crate (the plan named `fs4`, which std
//! replaced) and no `unsafe`.
//!
//! One API for every lock of the engine: a lock is an open `File`, taken without blocking and held until
//! `release`. A lock held by another handle, in this process or another, is an error of kind `WouldBlock`, as
//! `flock(LOCK_NB)` gives. The OS frees a lock when its holder process dies. std unlocks explicitly before closing
//! (amendment A8).
//!
//! Python interop (the two engines share one lock file during the port): both sides use `flock` on Unix, so they
//! exclude each other; on Windows both use `LockFileEx` with `LOCKFILE_FAIL_IMMEDIATELY`, Python on the byte at
//! offset 0 and std on the whole file (a range from offset 0 that includes that byte), so the ranges overlap.
//! The `test_*_holds_a_python_lock_*` tests run both directions against `memory_cli`'s own `locks` module.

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
#[expect(
    clippy::needless_pass_by_value,
    reason = "consuming it is the point: the handle is closed"
)]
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
    #[expect(
        clippy::print_stdout,
        reason = "tells the parent test the lock is held"
    )]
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

    // Interop with the Python engine (`memory_cli.core.platform.locks`): the two share one lock file during the
    // port, so a lock held by one side must stop the other. Needs a Python 3.12+ and runs `memory_cli` from the
    // repository; without Python the tests skip, except under CI (`CI` set), where that is a failure.

    fn python() -> Option<String> {
        let found = std::env::var("MEM_TEST_PYTHON").ok().or_else(|| {
            ["python3", "python"]
                .iter()
                .find_map(|name| super::super::executables::resolve(name, None, false))
        });
        let usable = found.filter(|python| {
            Command::new(python)
                .args(["-c", "import sys; sys.exit(sys.version_info < (3, 12))"])
                .status()
                .is_ok_and(|status| status.success())
        });
        assert!(
            usable.is_some() || std::env::var_os("CI").is_none(),
            "CI must provide Python 3.12+ for the lock interop tests"
        );
        usable
    }

    fn python_command(python: &str, code: &str, path: &Path) -> Command {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut command = Command::new(python);
        command
            .args(["-c", code])
            .arg(path)
            .env("PYTHONPATH", root)
            .current_dir(path.parent().unwrap());
        command
    }

    const PY_HOLD: &str = "import sys\n\
        from memory_cli.core.platform import locks\n\
        fd = locks.open_lock(sys.argv[1])\n\
        locks.try_lock(fd)\n\
        print('held', flush=True)\n\
        sys.stdin.readline()\n";

    const PY_TRY: &str = "import sys\n\
        from memory_cli.core.platform import locks\n\
        fd = locks.open_lock(sys.argv[1])\n\
        try:\n\
        \tlocks.try_lock(fd)\n\
        \tprint('got')\n\
        except BlockingIOError:\n\
        \tprint('busy')\n";

    fn python_tries(python: &str, path: &Path) -> String {
        let out = python_command(python, PY_TRY, path).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[test]
    fn test_a_rust_lock_stops_a_python_process_and_is_free_after_release() {
        let Some(python) = python() else { return };
        let (_dir, path) = path();
        let file = held(&path);
        assert_eq!(python_tries(&python, &path), "busy");
        release(file);
        assert_eq!(python_tries(&python, &path), "got");
    }

    #[test]
    fn test_a_python_lock_stops_a_rust_process_and_is_free_after_it_exits() {
        use std::io::{BufRead, BufReader};
        let Some(python) = python() else { return };
        let (_dir, path) = path();
        let mut child = python_command(&python, PY_HOLD, &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap().trim() == "held"));
        let ours = open_lock(&path, 0o600).unwrap();
        assert!(would_block(try_lock(&ours, false)), "Python holds it");
        assert!(is_held(&path));
        child.kill().unwrap();
        child.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while try_lock(&ours, false).is_err() {
            assert!(Instant::now() < deadline, "the Python lock was never freed");
            std::thread::sleep(Duration::from_millis(50));
        }
        release(ours);
    }
}
