//! `mem synthesis integrate --recover` and `mem synthesis split --recover` (`commands/integrate.py` `_integrate`,
//! `split_transaction.recover_split`): under the journal lock of `.integrate-recovery` or `.split-recovery`, a
//! pending journal is rolled back and cleared (`recovered`), else `nothing to recover`.
//!
//! Both folders hold version 2 journals. A refusal is printed as `mem: MESSAGE`, exit 2, and decided before any
//! restore write: a store that is not one, a link or another failure on the journal path or its lock, and a journal
//! that cannot be read (not UTF-8 or not JSON, an `original` that is not strict base64).

use crate::files;
use crate::memories::{Outcome, done, writable_store};
use crate::platform::file_journal::{FileJournal, JournalError, SPLIT_VERSION};
use crate::py::PyError;
use std::path::Path;

/// The journal folder of `mem synthesis integrate`.
pub const INTEGRATE_FOLDER: &str = ".integrate-recovery";
/// The journal folder of `mem synthesis split`.
pub use crate::platform::store_write::SPLIT_FOLDER;

fn refused(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

fn said(line: &str) -> Outcome {
    done(format!("{line}\n"), String::new(), 0)
}

/// The work under the lock; `Err` is a failure of Python's to word with `mem: `, or a hand-over.
fn under_lock(journal: &FileJournal) -> Result<&'static str, Outcome> {
    let pending = journal.pending().map_err(|error| refused(&error.message))?;
    if !pending {
        return Ok("nothing to recover");
    }
    match journal.rollback() {
        Ok(()) => {}
        Err(JournalError::Py(error)) => return Err(refused(&error.message)),
        Err(JournalError::OnlyPython) => return Err(unreadable(journal)),
    }
    journal.clear().map_err(|error| refused(&error.message))?;
    Ok("recovered")
}

fn unreadable(journal: &FileJournal) -> Outcome {
    refused(&format!(
        "{} is not a readable recovery journal; restore it or move it away",
        journal.journal_path().display()
    ))
}

/// The answer of `--recover` for the journal `folder` of the store at `store`.
#[must_use]
pub fn recover(store: Option<&Path>, folder: &str) -> Outcome {
    let root = match writable_store(store) {
        Ok(root) => files::resolve(root),
        Err(outcome) => return outcome,
    };
    let journal = match FileJournal::new(&root, folder, SPLIT_VERSION) {
        Ok(journal) => journal,
        Err(error) => return refused(&error.message),
    };
    // read-only: a link on the journal's path is refused before any folder or lock file is made
    if let Err(error) = journal.pending() {
        return refused(&error.message);
    }
    // read-only too: a journal that is no readable text is refused before the lock file is made
    if journal.pending().is_ok_and(|pending| pending) && journal.is_only_python() {
        return unreadable(&journal);
    }
    let answer: Result<Result<&str, Outcome>, PyError> = journal.locked(|| under_lock(&journal));
    match answer {
        Ok(Ok(line)) => said(line),
        Ok(Err(outcome)) => outcome,
        Err(error) => refused(&error.message),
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
    fn a_journal_that_is_not_json_and_a_missing_store_are_refused_without_a_write() {
        let (_dir, root) = store();
        std::fs::create_dir(root.join(SPLIT_FOLDER)).expect("folder");
        std::fs::write(root.join(SPLIT_FOLDER).join("journal.json"), "not json").expect("journal");
        let (stdout, stderr, code) = text(recover(Some(&root), SPLIT_FOLDER));
        assert_eq!((stdout.as_str(), code), ("", 2));
        assert!(stderr.contains("journal.json is not a readable recovery journal"));
        assert!(!root.join(SPLIT_FOLDER).join("run.lock").exists());
        let (stdout, stderr, code) = text(recover(None, SPLIT_FOLDER));
        assert_eq!((stdout.as_str(), code), ("", 2));
        assert!(stderr.contains("no writable store"), "{stderr}");
    }
}
