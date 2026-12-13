//! Mirrors `memory_cli/core/store_history/merge_apply.py`: a store merge in two steps (`read-tree`, then
//! `update-ref`), the marker that records it, and the recovery of one that was cut.
//!
//! The caller holds the commit lock; each write of memory files also takes the memory write lock, innermost, as
//! Python does (`_writing`). Errors keep Python's three kinds in [`Stop`]: a call killed at its timeout (the marker
//! stays), a git failure and a file error, because the sync words them alike (`timeout` or `other`) but the rollback
//! tells them apart.

use super::git_run::{self, Failure, Output, Runner};
use crate::files;
use crate::platform::safe_io;
use crate::platform::write_lock::{self, LockError};
use crate::py;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// `<old head> <new commit>` while a merge is applied.
pub const MERGING_NAME: &str = "mem-merging";
pub const INTERRUPTED_TEXT: &str = "a store merge was interrupted: run mem history commit again";

/// `_Merge`: HEAD when the merge was computed, and the commit HEAD moves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    pub old: String,
    pub new: String,
}

/// Why a step stopped: `GitTimeoutError`, any other `GitError`, or an `OSError`; each carries Python's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Timeout(String),
    Git(String),
    Io(String),
}

impl Stop {
    /// The text `str(exception)` gives.
    #[must_use]
    pub fn text(self) -> String {
        let (Self::Timeout(text) | Self::Git(text) | Self::Io(text)) = self;
        text
    }
}

type Done<T> = Result<T, Stop>;

/// The store a merge is applied to: git for it and the folder of the memory write lock.
pub struct Ctx<'a> {
    pub runner: &'a dyn Runner,
    pub store: &'a Path,
    pub state: Option<&'a Path>,
}

/// The blob ids in the trees of the old head and of the new commit; `None`: no such path.
struct Change {
    path: String,
    old: Option<String>,
    new: Option<String>,
}

fn io_stop(path: &Path, error: &std::io::Error) -> Stop {
    Stop::Io(files::io_error(path, error).message)
}

fn missing_ok(path: &Path) -> Done<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(io_stop(path, &error)),
        _ => Ok(()),
    }
}

impl Ctx<'_> {
    fn marker(&self) -> PathBuf {
        self.store.join(".git").join(MERGING_NAME)
    }

    fn run(&self, args: &[&str]) -> Done<Output> {
        git_run::attempt(self.runner, args).map_err(|Failure { error, timeout }| {
            if timeout {
                Stop::Timeout(error.0)
            } else {
                Stop::Git(error.0)
            }
        })
    }

    fn git(&self, args: &[&str]) -> Done<String> {
        self.run(args)
            .map(|done| String::from_utf8_lossy(&done.stdout).into_owned())
    }

    /// `git_run._rev`.
    ///
    /// # Errors
    /// The failed call.
    pub fn rev(&self, rev: &str) -> Done<String> {
        Ok(py::strip(&self.git(&["rev-parse", "--verify", rev])?).to_owned())
    }

    /// `_writing`: the memory write lock around one read-modify-write of working files. A lock that stays busy
    /// acts as a timeout: the marker stays and the next commit point finishes or rolls back.
    fn writing<T>(&self, block: impl FnOnce() -> Done<T>) -> Done<T> {
        let Some(state) = self.state else {
            return Err(Stop::Io(write_lock::NO_STATE_FOLDER.to_owned()));
        };
        match write_lock::held(state, None, block) {
            Ok(done) => done,
            Err(LockError::Busy(busy)) => Err(Stop::Timeout(busy.to_string())),
            Err(LockError::Io(error)) => Err(Stop::Io(error.to_string())),
            Err(LockError::NoStateFolder) => Err(Stop::Io(write_lock::NO_STATE_FOLDER.to_owned())),
        }
    }

    /// `_read_marker`: `None` without a marker or with one that cannot be finished (it is dropped).
    fn read_marker(&self) -> Done<Option<Merge>> {
        let marker = self.marker();
        let bytes = match fs::read(&marker) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => {
                missing_ok(&marker)?;
                return Ok(None);
            }
        };
        let text = String::from_utf8(bytes).unwrap_or_default();
        let [old, new] = text.split_whitespace().collect::<Vec<_>>()[..] else {
            missing_ok(&marker)?;
            return Ok(None);
        };
        Ok(Some(Merge {
            old: old.to_owned(),
            new: new.to_owned(),
        }))
    }

    fn readable(&self, rev: &str) -> Done<bool> {
        match self.run(&["cat-file", "-e", &format!("{rev}^{{commit}}")]) {
            Ok(_) => Ok(true),
            Err(Stop::Git(_)) => Ok(false),
            Err(other) => Err(other),
        }
    }

    /// `_changes`: the paths whose blob differs between the trees of the old head and of the new commit.
    fn changes(&self, merge: &Merge) -> Done<Vec<Change>> {
        let raw = self.git(&[
            "diff-tree",
            "-r",
            "--no-renames",
            "-z",
            &merge.old,
            &merge.new,
        ])?;
        let fields: Vec<&str> = raw.split('\0').collect();
        let blob = |id: &str| (!id.bytes().all(|b| b == b'0')).then(|| id.to_owned());
        fields
            .iter()
            .step_by(2)
            .zip(fields.iter().skip(1).step_by(2))
            .map(|(meta, path)| {
                let words: Vec<&str> = meta.split_whitespace().collect();
                let [_, _, old, new, ..] = words[..] else {
                    return Err(Stop::Io(format!("diff-tree: unreadable line {meta:?}")));
                };
                Ok(Change {
                    path: (*path).to_owned(),
                    old: blob(old),
                    new: blob(new),
                })
            })
            .collect()
    }

    /// `_work_blob`: the blob id of the working-tree file; `None` when absent, `?` for anything that is not a
    /// regular file.
    fn work_blob(&self, path: &str) -> Done<Option<String>> {
        let target = self.store.join(path);
        if fs::symlink_metadata(&target).is_err() {
            return Ok(None);
        }
        if files::is_link(&target) || !target.is_file() {
            return Ok(Some("?".to_owned()));
        }
        Ok(Some(
            py::strip(&self.git(&["hash-object", "--", path])?).to_owned(),
        ))
    }

    fn remove_empty_parents(&self, target: &Path) {
        for folder in target.ancestors().skip(1) {
            if folder == self.store || fs::remove_dir(folder).is_err() {
                return;
            }
        }
    }

    /// `_undo_write`: put `change.path` back to the old head's blob when the merge wrote it; a file a writer
    /// changed stays.
    fn undo_write(&self, change: &Change) -> Done<()> {
        self.writing(|| {
            // a writer between the check and the write would lose its update
            let work = self.work_blob(&change.path)?;
            if work != change.new || work == change.old {
                return Ok(());
            }
            let target = self.store.join(&change.path);
            let Some(old) = &change.old else {
                missing_ok(&target)?;
                self.remove_empty_parents(&target);
                return Ok(());
            };
            if let Some(folder) = target.parent() {
                fs::create_dir_all(folder).map_err(|error| io_stop(folder, &error))?;
            }
            let blob = self.run(&["cat-file", "blob", old])?.stdout;
            safe_io::replace_file(&target, &blob, None).map_err(|error| io_stop(&target, &error))
        })
    }

    /// `_index_holds`: the index is exactly the tree of `rev`.
    fn index_holds(&self, rev: &str) -> Done<bool> {
        match self.run(&["diff-index", "--cached", "--quiet", rev]) {
            Ok(_) => Ok(true),
            Err(Stop::Git(_)) => Ok(false),
            Err(other) => Err(other),
        }
    }

    /// `_roll_back`: undo what a `read-tree` that failed may have written, then the marker goes; the index is the
    /// old head's again. The index goes first: a stop at any later step leaves the index at the old head and some
    /// files at the new commit, the half-applied case this rolls back again. A timeout keeps the marker.
    fn roll_back(&self, merge: &Merge) -> Done<()> {
        if !self.index_holds(&merge.old)? {
            self.git(&["read-tree", &merge.old])?;
        }
        if self.readable(&merge.new)? {
            for change in self.changes(merge)? {
                self.undo_write(&change)?;
            }
        }
        missing_ok(&self.marker())
    }

    fn roll_back_or_report(&self, merge: &Merge) -> Done<()> {
        match self.roll_back(merge) {
            Err(Stop::Git(_)) => Err(Stop::Git(INTERRUPTED_TEXT.to_owned())),
            other => other,
        }
    }

    /// `_tree_behind_index`: the index holds the new commit while a path it changes still has the old content in
    /// the files (only a rollback cut after it undid the files leaves this state).
    fn tree_behind_index(&self, merge: &Merge) -> Done<bool> {
        if !self.index_holds(&merge.new)? {
            return Ok(false);
        }
        for change in self.changes(merge)? {
            if self.work_blob(&change.path)? == change.old {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `_read_tree_forward`: whether `read-tree -m -u` applied the merge to the index and the files.
    fn read_tree_forward(&self, merge: &Merge) -> Done<bool> {
        // `read-tree -u` checks the files against the old head, then rewrites them
        let done = self.writing(|| {
            self.git(&["read-tree", "-m", "-u", &merge.old, &merge.new])
                .map(drop)
        });
        match done {
            Ok(()) => Ok(true),
            Err(Stop::Git(_)) => Ok(false),
            Err(other) => Err(other),
        }
    }

    /// `_move_head`: HEAD to the new commit, then the marker goes.
    fn move_head(&self, merge: &Merge) -> Done<()> {
        self.git(&["update-ref", "HEAD", &merge.new, &merge.old])?;
        missing_ok(&self.marker())
    }

    fn finish_or_roll_back(&self, merge: &Merge) -> Done<()> {
        if self.tree_behind_index(merge)? || !self.read_tree_forward(merge)? {
            return self.roll_back_or_report(merge);
        }
        match self.move_head(merge) {
            Err(Stop::Git(_)) => Err(Stop::Git(INTERRUPTED_TEXT.to_owned())),
            other => other,
        }
    }

    /// `finish_interrupted_merge`: finish a merge cut between `read-tree` and `update-ref`, or roll it back; the
    /// caller holds the commit lock. A marker whose old head is still HEAD gets its `read-tree` and `update-ref`
    /// again; when `read-tree` fails the merge is rolled back and the commit goes on. Any other marker is dropped.
    ///
    /// # Errors
    /// [`Stop::Timeout`] when a call timed out (the marker stays); [`Stop::Git`] when it can neither finish nor
    /// roll back: until then the index may hold the merged files, so nothing may be committed.
    pub fn finish_interrupted(&self) -> Done<()> {
        let Some(merge) = self.read_marker()? else {
            return Ok(());
        };
        if self.rev("HEAD")? != merge.old {
            return missing_ok(&self.marker());
        }
        self.finish_or_roll_back(&merge)
    }

    /// `apply_merge`: apply `merge` to the index, the files and HEAD, under the commit lock and with HEAD at
    /// `merge.old`. `true` once HEAD is the new commit and the marker is gone; `false` when git refused (local
    /// changes in the way) or died: what it may have written is rolled back and the marker is gone.
    ///
    /// # Errors
    /// [`Stop::Timeout`] when a call was killed (the marker stays, `finish_interrupted` recovers), anything else
    /// when the rollback itself failed.
    pub fn apply(&self, merge: &Merge) -> Done<bool> {
        let marker = self.marker();
        fs::write(&marker, format!("{} {}\n", merge.old, merge.new))
            .map_err(|error| io_stop(&marker, &error))?;
        if !self.read_tree_forward(merge)? {
            self.roll_back(merge)?;
            return Ok(false);
        }
        self.move_head(merge)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
