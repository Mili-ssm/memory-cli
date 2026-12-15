//! `mem import-recover` (`commands/sources.py` `cmd_import_recover`, `import_recovery`): under the lock of
//! `.import-recovery`, a pending journal is rolled back, the index rebuilt and the journal cleared.
//!
//! Python's refusals print `mem: import recovery failed: MESSAGE`, exit 2. Handed over before any restore write: a
//! journal path with a link, a journal text Python alone words; after the rollback, an index this port cannot
//! rebuild (the files are restored and the journal stays, so Python finishes the job).

use crate::files;
use crate::memories::{Outcome, done};
use crate::notes::apply_index;
use crate::platform::file_journal::{FileJournal, JournalError};
use crate::py::PyError;
use std::path::Path;

const FOLDER: &str = ".import-recovery";
const BUSY: &str = "another import or recovery is running";

fn failed(message: &str) -> Outcome {
    done(
        String::new(),
        format!("mem: import recovery failed: {message}\n"),
        2,
    )
}

/// The work under the lock: whether a journal was rolled back.
fn under_lock(root: &Path, journal: &FileJournal) -> Result<bool, Outcome> {
    let pending = journal
        .pending()
        .map_err(|_| Outcome::unported("a journal path Python refuses"))?;
    if !pending {
        return Ok(false);
    }
    match journal.rollback() {
        Ok(()) => {}
        Err(JournalError::Py(error)) => return Err(failed(&error.message)),
        Err(JournalError::OnlyPython) => {
            return Err(Outcome::unported("a journal text Python alone words"));
        }
    }
    if apply_index(root).is_err() {
        return Err(Outcome::unported("an index this port cannot rebuild"));
    }
    journal.clear().map_err(|error| failed(&error.message))?;
    Ok(true)
}

/// The answer of `mem import-recover` for the store at `store`.
#[must_use]
pub fn recover_import(store: &Path) -> Outcome {
    let root = files::resolve(store);
    let Ok(journal) = FileJournal::new(&root, FOLDER, 1) else {
        return Outcome::unported("a journal Python refuses");
    };
    // read-only: a link on the journal's path, or a text Python alone words, before any folder or lock file is made
    match journal.pending() {
        Err(_) => return Outcome::unported("a journal path Python refuses"),
        Ok(true) if journal.is_only_python() => {
            return Outcome::unported("a journal text Python alone words");
        }
        Ok(_) => {}
    }
    let answer: Result<Result<bool, Outcome>, PyError> =
        journal.locked(|| under_lock(&root, &journal));
    match answer {
        Ok(Ok(recovered)) => done(
            if recovered {
                "Interrupted import rolled back.\n"
            } else {
                "No interrupted import.\n"
            }
            .to_owned(),
            String::new(),
            0,
        ),
        Ok(Err(outcome)) => outcome,
        Err(error) if error.message == BUSY => failed(BUSY),
        Err(_) => Outcome::unported("a lock Python words itself"),
    }
}
