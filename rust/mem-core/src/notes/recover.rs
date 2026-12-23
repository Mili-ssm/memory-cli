//! `mem synthesis integrate --recover` and `mem synthesis split --recover` (`commands/integrate.py` `_integrate`,
//! `split_transaction.recover_split`): under the journal lock of `.integrate-recovery` or `.split-recovery`, a
//! pending journal is rolled back and cleared (`recovered`), else `nothing to recover`.
//!
//! Both folders hold version 2 journals. Python's refusals are printed as `mem: MESSAGE`, exit 2. The deferrals,
//! all decided before any restore write: a store that is not a store, a root this port cannot read as UTF-8, a
//! link or another failure on the journal path or its lock, and a journal text Python alone words (not UTF-8 or not
//! JSON, an `original` that is not strict base64).

use crate::files;
use crate::memories::{Outcome, done, writable_store};
use crate::platform::file_journal::{FileJournal, JournalError, SPLIT_VERSION};
use crate::py::PyError;
use std::path::Path;

/// The journal folder of `mem synthesis integrate`.
pub const INTEGRATE_FOLDER: &str = ".integrate-recovery";
/// The journal folder of `mem synthesis split`.
pub use crate::platform::store_write::SPLIT_FOLDER;

const BUSY: &str = "another file operation or recovery is running";

fn refused(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

fn said(line: &str) -> Outcome {
    done(format!("{line}\n"), String::new(), 0)
}

/// The work under the lock; `Err` is a failure of Python's to word with `mem: `, or a hand-over.
fn under_lock(journal: &FileJournal) -> Result<&'static str, Outcome> {
    let pending = journal
        .pending()
        .map_err(|_| Outcome::unported("a journal path Python refuses"))?;
    if !pending {
        return Ok("nothing to recover");
    }
    match journal.rollback() {
        Ok(()) => {}
        Err(JournalError::Py(error)) => return Err(refused(&error.message)),
        Err(JournalError::OnlyPython) => {
            return Err(Outcome::unported("a journal text Python alone words"));
        }
    }
    journal.clear().map_err(|error| refused(&error.message))?;
    Ok("recovered")
}

/// The answer of `--recover` for the journal `folder` of the store at `store`.
#[must_use]
pub fn recover(store: Option<&Path>, folder: &str) -> Outcome {
    let root = match writable_store(store) {
        Ok(root) => files::resolve(root),
        Err(outcome) => return outcome,
    };
    let Ok(journal) = FileJournal::new(&root, folder, SPLIT_VERSION) else {
        return Outcome::unported("a journal Python refuses");
    };
    // read-only: a link on the journal's path is Python's to word, before any folder or lock file is made
    if journal.pending().is_err() {
        return Outcome::unported("a journal path Python refuses");
    }
    // read-only too: a journal text Python alone words is handed over before the lock file is made
    if journal.pending().is_ok_and(|pending| pending) && journal.is_only_python() {
        return Outcome::unported("a journal text Python alone words");
    }
    let answer: Result<Result<&str, Outcome>, PyError> = journal.locked(|| under_lock(&journal));
    match answer {
        Ok(Ok(line)) => said(line),
        Ok(Err(outcome)) => outcome,
        Err(error) if error.message == BUSY => refused(BUSY),
        Err(_) => Outcome::unported("a lock Python words itself"),
    }
}

#[cfg(test)]
mod tests {
    use super::{INTEGRATE_FOLDER, SPLIT_FOLDER, recover};
    use crate::memories::Outcome;

    fn store() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("a folder");
        let root = std::fs::canonicalize(dir.path()).expect("a real path");
        std::fs::write(root.join("mem-store.yaml"), "{}\n").expect("marker");
        (dir, root)
    }

    fn text(outcome: Outcome) -> (String, String, i32) {
        match outcome {
            Outcome::Done {
                stdout,
                stderr,
                code,
            } => (stdout, stderr, code),
            Outcome::Defer(why) => panic!("deferred: {why:?}"),
        }
    }

    #[test]
    fn no_journal_is_nothing_to_recover_and_leaves_the_lock_folder() {
        let (_dir, root) = store();
        for folder in [INTEGRATE_FOLDER, SPLIT_FOLDER] {
            let answer = text(recover(Some(&root), folder));
            assert_eq!(answer, ("nothing to recover\n".into(), String::new(), 0));
            assert!(root.join(folder).join("run.lock").exists());
        }
    }

    #[test]
    fn a_pending_journal_is_rolled_back_and_cleared() {
        let (_dir, root) = store();
        std::fs::write(root.join("a.md"), "new").expect("file");
        let original = "b2xk";
        let after = crate::platform::file_journal::sha256_hex(b"new");
        std::fs::create_dir(root.join(SPLIT_FOLDER)).expect("folder");
        let journal = format!(
            "{{\"version\": 2, \"entries\": [{{\"path\": \"a.md\", \"original\": \"{original}\", \"after\": \"{after}\"}}]}}"
        );
        std::fs::write(root.join(SPLIT_FOLDER).join("journal.json"), journal).expect("journal");
        let answer = text(recover(Some(&root), SPLIT_FOLDER));
        assert_eq!(answer, ("recovered\n".into(), String::new(), 0));
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).expect("a"),
            "old"
        );
        assert!(!root.join(SPLIT_FOLDER).join("journal.json").exists());
    }

    #[test]
    fn a_journal_of_another_shape_is_refused_as_python_words_it() {
        let (_dir, root) = store();
        std::fs::create_dir(root.join(INTEGRATE_FOLDER)).expect("folder");
        std::fs::write(root.join(INTEGRATE_FOLDER).join("journal.json"), "{}").expect("journal");
        let answer = text(recover(Some(&root), INTEGRATE_FOLDER));
        assert_eq!(
            answer,
            (
                String::new(),
                "mem: invalid file recovery journal\n".into(),
                2
            )
        );
    }

    #[test]
    fn a_journal_that_is_not_json_and_a_missing_store_are_handed_over() {
        let (_dir, root) = store();
        std::fs::create_dir(root.join(SPLIT_FOLDER)).expect("folder");
        std::fs::write(root.join(SPLIT_FOLDER).join("journal.json"), "not json").expect("journal");
        assert!(matches!(
            recover(Some(&root), SPLIT_FOLDER),
            Outcome::Defer(_)
        ));
        assert!(!root.join(SPLIT_FOLDER).join("run.lock").exists());
        assert!(matches!(recover(None, SPLIT_FOLDER), Outcome::Defer(_)));
    }
}
