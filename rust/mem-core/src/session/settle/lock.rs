//! `.settle-lock` (`settle/verdicts.py::locked`): two settle commands never change the settle files at once.

use super::state::refusal;
use crate::files::{io_error, os_message};
use crate::memories::{Outcome, done};
use crate::platform::locks;
use std::io::ErrorKind;
use std::path::Path;

const LOCK_NAME: &str = ".settle-lock";
const BUSY: &str =
    "mem: another mem settle command is running: nothing was changed, try again later\n";

/// Runs `body` holding the lock without waiting: busy answers as Python does (`BusyError` is a `ValueError`, so
/// exit 2). A lock that cannot be opened (a link, a folder, no permission) or taken is the `OSError` Python
/// prints, exit 2; the file `open_lock` created stays, as in Python.
pub(super) fn held(
    folder: &Path,
    body: impl FnOnce() -> Result<Outcome, Outcome>,
) -> Result<Outcome, Outcome> {
    let path = folder.join(LOCK_NAME);
    let lock = match locks::open_lock(&path, 0o600) {
        Ok(lock) => lock,
        Err(error) => return Ok(refusal(&io_error(&path, &error).message)),
    };
    match locks::try_lock(&lock, false) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::WouldBlock => {
            locks::release(lock);
            return Ok(done(String::new(), BUSY.to_owned(), 2));
        }
        Err(error) => {
            locks::release(lock);
            return Ok(unlockable(&error));
        }
    }
    let outcome = body();
    locks::release(lock);
    outcome
}

/// `fcntl.flock`'s `OSError`: `[Errno N] text`, with no file name. On Windows Python raises
/// `ctypes.WinError(GetLastError())` from `LockFileEx`, `[WinError N] ` plus `FormatError(N).strip()` (the final dot
/// kept, unlike the `OSError`s of `open`), and the text `std` gives for the code is not known to be that of
/// `FormatError`: `ByteExact` until a Windows run proves it.
fn unlockable(error: &std::io::Error) -> Outcome {
    match error.raw_os_error() {
        Some(errno) if cfg!(unix) => refusal(&format!("[Errno {errno}] {}", os_message(error))),
        _ => Outcome::byte_exact(
            "a LockFileEx failure Python words with ctypes.WinError (FormatError text, final dot kept)",
        ),
    }
}
