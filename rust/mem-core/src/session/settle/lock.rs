//! `.settle-lock` (`settle/verdicts.py::locked`): two settle commands never change the settle files at once.

use crate::memories::{Outcome, defer_unported, done};
use crate::platform::locks;
use std::io::ErrorKind;
use std::path::Path;

const LOCK_NAME: &str = ".settle-lock";
const BUSY: &str =
    "mem: another mem settle command is running: nothing was changed, try again later\n";

/// Runs `body` holding the lock without waiting: busy answers as Python does (`BusyError` is a `ValueError`, so
/// exit 2). A lock that cannot be opened or taken otherwise is Python's to word.
pub(super) fn held(
    folder: &Path,
    body: impl FnOnce() -> Result<Outcome, Outcome>,
) -> Result<Outcome, Outcome> {
    let Ok(lock) = locks::open_lock(&folder.join(LOCK_NAME), 0o600) else {
        return defer_unported("a settle lock Python words the failure of");
    };
    match locks::try_lock(&lock, false) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::WouldBlock => {
            locks::release(lock);
            return Ok(done(String::new(), BUSY.to_owned(), 2));
        }
        Err(_) => {
            locks::release(lock);
            return defer_unported("a settle lock that cannot be taken");
        }
    }
    let outcome = body();
    locks::release(lock);
    outcome
}
