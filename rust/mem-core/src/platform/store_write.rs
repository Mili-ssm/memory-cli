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
    appends: Vec<Append>,
}

/// Text added to a file that others may add to as well.
#[derive(Debug)]
struct Append {
    path: PathBuf,
    text: String,
    /// The length of the file before; `None` for one that did not exist.
    before: Option<u64>,
}

impl Written {
    /// Records a file that was, or is about to be, written; `before` is what it held.
    pub fn file(&mut self, path: &Path, before: Option<Vec<u8>>) {
        self.files.push((path.to_owned(), before));
    }

    /// Appends `text` to the file at `path` and records it, so that putting back takes out only this text and keeps
    /// what other processes added.
    ///
    /// # Errors
    /// The stat, open or write error; a partial write is still recorded.
    pub fn append(&mut self, path: &Path, text: &str) -> io::Result<()> {
        let before = match std::fs::metadata(path) {
            Ok(found) => Some(found.len()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        self.appends.push(Append {
            path: path.to_owned(),
            text: text.to_owned(),
            before,
        });
        safe_io::append_text(path, text)
    }

    /// Records a rename that was done. A file recorded under `from` is put back after the rename is.
    pub fn moved(&mut self, from: &Path, to: &Path) {
        self.moves.push((from.to_owned(), to.to_owned()));
    }

    /// Renames back, then puts every file back and takes the appended texts out, newest first. All of it is
    /// attempted.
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
        for added in self.appends.iter().rev() {
            if let Err(why) = take_out(added) {
                left.push(why);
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

/// Removes the appended text, or the start of it that a failed write left at the end. A line appended between the
/// read and the replace here is lost: the store has no lock that every writer takes.
fn take_out(added: &Append) -> Result<(), String> {
    let path = added.path.as_path();
    let failed = |error: io::Error| files::io_error(path, &error).message;
    let now = match std::fs::read(path) {
        Ok(now) => now,
        Err(error) if error.kind() == io::ErrorKind::NotFound && added.before.is_none() => {
            return Ok(());
        }
        Err(error) => return Err(failed(error)),
    };
    let text = added.text.as_bytes();
    let before = usize::try_from(added.before.unwrap_or(0)).unwrap_or(usize::MAX);
    let whole = now
        .windows(text.len().max(1))
        .rposition(|window| window == text);
    let (at, len) = if let Some(at) = whole {
        (at, text.len())
    } else {
        let tail = now.get(before..).unwrap_or_default();
        match (1..text.len()).rev().find(|&k| tail.ends_with(&text[..k])) {
            Some(partial) => (now.len() - partial, partial),
            None if now.len() == before => (before, 0),
            None => {
                return Err(format!(
                    "{}: the lines this command added were not found, so it was left as it is",
                    path.display()
                ));
            }
        }
    };
    let rest = [&now[..at], &now[at + len..]].concat();
    if rest.is_empty() && added.before.is_none() {
        std::fs::remove_file(path).map_err(failed)
    } else if len == 0 {
        Ok(())
    } else {
        safe_io::replace_file(path, &rest, None).map_err(failed)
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

    #[test]
    fn a_line_appended_after_ours_survives_the_rollback() {
        let dir = tempfile::tempdir().expect("dir");
        let (log, new) = (dir.path().join("log"), dir.path().join("new"));
        std::fs::write(&log, "old\n").expect("log");
        let mut written = Written::default();
        written.append(&log, "ours\n").expect("append");
        written.append(&new, "ours\n").expect("append");
        for path in [&log, &new] {
            crate::platform::safe_io::append_text(path, "theirs\n").expect("append");
        }

        written.put_back().expect("put back");

        assert_eq!(std::fs::read_to_string(&log).expect("log"), "old\ntheirs\n");
        assert_eq!(std::fs::read_to_string(&new).expect("new"), "theirs\n");
    }

    #[test]
    fn a_partial_append_is_cut_off_and_a_log_without_our_text_is_left_and_named() {
        let dir = tempfile::tempdir().expect("dir");
        let (log, new) = (dir.path().join("log"), dir.path().join("new"));
        std::fs::write(&log, "old\n").expect("log");
        let mut written = Written::default();
        written.append(&log, "ours\n").expect("append");
        std::fs::write(&log, "old\nou").expect("partial");
        written.put_back().expect("put back");
        assert_eq!(std::fs::read_to_string(&log).expect("log"), "old\n");

        let mut written = Written::default();
        written.append(&new, "ours\n").expect("append");
        std::fs::write(&new, "rewritten by another\n").expect("rewrite");
        let left = written.put_back().expect_err("not found");
        assert!(
            left.contains("new") && left.contains("left as it is"),
            "{left}"
        );
        assert_eq!(
            std::fs::read_to_string(&new).expect("new"),
            "rewritten by another\n"
        );
    }
}
