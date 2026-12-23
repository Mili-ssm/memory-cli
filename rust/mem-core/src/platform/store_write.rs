//! The names of the store's bookkeeping files, and the record of what a command that changes several files has
//! written, so that it can put all of it back.

use crate::files;
use crate::platform::safe_io;
use std::io;
use std::path::{Path, PathBuf};

/// The undo log beside the files it records.
pub const CURATION_LOG: &str = ".curation-log";
/// The journal folder of a split.
pub const SPLIT_FOLDER: &str = ".split-recovery";
/// The state of the settle runs.
pub const SETTLE_STATE: &str = ".settle-state.json";

/// The bytes of `path` as they are now, to put back later; `None` when there is no file.
///
/// # Errors
/// Any read error but a missing file: what cannot be read cannot be put back.
pub fn read_before(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// What a command has changed so far.
#[derive(Debug, Default)]
pub struct Written {
    /// Each file with its bytes before the change; `None` for one that did not exist.
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
    /// Each rename done, from and to.
    moves: Vec<(PathBuf, PathBuf)>,
}

impl Written {
    /// Records a file that was, or is about to be, written; `before` is what it held.
    pub fn file(&mut self, path: &Path, before: Option<Vec<u8>>) {
        self.files.push((path.to_owned(), before));
    }

    /// Records a rename that was done. A file recorded under `from` is put back after the rename is.
    pub fn moved(&mut self, from: &Path, to: &Path) {
        self.moves.push((from.to_owned(), to.to_owned()));
    }

    /// Renames back, then puts every file back, newest first. All of it is attempted.
    ///
    /// # Errors
    /// Every file or folder left changed, with the system's words.
    pub fn put_back(&self) -> Result<(), String> {
        let mut left = Vec::new();
        let mut stuck: Vec<&Path> = Vec::new();
        for (from, to) in self.moves.iter().rev() {
            if let Err(error) = std::fs::rename(to, from) {
                let why = files::io_error(to, &error).message;
                left.push(format!("{} (still at {})", from.display(), why));
                stuck.push(from);
            }
        }
        for (path, before) in self.files.iter().rev() {
            // writing under the old name of a file that stayed at its new one would make a second copy
            if stuck.iter().any(|from| path.starts_with(from)) {
                continue;
            }
            if let Err(error) = restore(path, before.as_deref()) {
                left.push(files::io_error(path, &error).message);
            }
        }
        if left.is_empty() {
            Ok(())
        } else {
            Err(left.join("; "))
        }
    }

    /// Puts everything back and words the failure `why`: with `restored` added when all of it is back, else with
    /// what could not be put back.
    #[must_use]
    pub fn report(&self, why: &str, restored: &str) -> String {
        match self.put_back() {
            Ok(()) => format!("{why}{restored}"),
            Err(left) => format!("{why}; could not put back: {left}"),
        }
    }
}

/// A file that already holds `before` is left alone, so one that was never changed cannot fail the rollback.
fn restore(path: &Path, before: Option<&[u8]>) -> io::Result<()> {
    match before {
        Some(bytes) if std::fs::read(path).is_ok_and(|now| now == bytes) => Ok(()),
        Some(bytes) => safe_io::replace_file(path, bytes, None),
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Written, read_before};

    #[test]
    fn files_and_renames_are_put_back_and_a_new_file_goes() {
        let dir = tempfile::tempdir().expect("dir");
        let (a, b, new) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("new"),
        );
        std::fs::write(&a, "1").expect("a");
        let mut written = Written::default();
        written.file(&a, read_before(&a).expect("read"));
        written.file(&new, read_before(&new).expect("read"));
        std::fs::write(&a, "2").expect("a");
        std::fs::write(&new, "x").expect("new");
        std::fs::rename(&a, &b).expect("rename");
        written.moved(&a, &b);

        written.put_back().expect("put back");

        assert_eq!(std::fs::read_to_string(&a).expect("a"), "1");
        assert!(!b.exists() && !new.exists());
    }

    #[test]
    fn a_file_that_cannot_be_put_back_is_named_and_the_others_are_put_back() {
        let dir = tempfile::tempdir().expect("dir");
        let (a, blocked) = (dir.path().join("a"), dir.path().join("blocked"));
        std::fs::write(&a, "2").expect("a");
        std::fs::create_dir_all(blocked.join("inside")).expect("folder");
        let mut written = Written::default();
        written.file(&a, Some(b"1".to_vec()));
        written.file(&blocked, Some(b"old".to_vec()));

        let said = written.report("why", "; nothing was written");

        assert!(said.starts_with("why; could not put back: "), "{said}");
        assert!(said.contains("blocked"), "{said}");
        assert_eq!(std::fs::read_to_string(&a).expect("a"), "1");
    }
}
