//! `mem import-recover` (`commands/sources.py` `cmd_import_recover`, `import_recovery`): under the lock of
//! `.import-recovery`, a pending journal is rolled back, the index rebuilt and the journal cleared.
//!
//! Refusals print `mem: import recovery failed: MESSAGE`, exit 2. A journal that cannot be read restores nothing;
//! when the index cannot be rebuilt the files are restored and the journal stays.

use crate::files;
use crate::memories::{Outcome, done};
use crate::notes::apply_index;
use crate::platform::file_journal::{FileJournal, JournalError};
use crate::py::PyError;
use std::path::Path;

const FOLDER: &str = ".import-recovery";

fn failed(message: &str) -> Outcome {
    done(
        String::new(),
        format!("mem: import recovery failed: {message}\n"),
        2,
    )
}

/// The work under the lock: whether a journal was rolled back.
fn under_lock(root: &Path, journal: &FileJournal) -> Result<bool, Outcome> {
    let pending = journal.pending().map_err(|error| failed(&error.message))?;
    if !pending {
        return Ok(false);
    }
    match journal.rollback() {
        Ok(()) => {}
        Err(JournalError::Py(error)) => return Err(failed(&error.message)),
        Err(JournalError::OnlyPython) => {
            return Err(failed(&format!(
                "{} is not a readable recovery journal; restore it or move it away",
                journal.journal_path().display()
            )));
        }
    }
    if apply_index(root).is_err() {
        return Err(failed(
            "the files are restored but the index cannot be rebuilt; run mem check, then mem import-recover again",
        ));
    }
    journal.clear().map_err(|error| failed(&error.message))?;
    Ok(true)
}

/// The answer of `mem import-recover` for the store at `store`.
#[must_use]
pub fn recover_import(store: &Path) -> Outcome {
    let root = files::resolve(store);
    let journal = match FileJournal::new(&root, FOLDER, 1) {
        Ok(journal) => journal,
        Err(error) => return failed(&error.message),
    };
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
        Err(error) => failed(&error.message),
    }
}
