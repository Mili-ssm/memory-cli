//! `mem synthesis split --undo GROUP` (`split_transaction.undo_split`): under the journal lock, the receipt of an
//! applied group puts every file back and marks the group undone, through the journal of the apply. A file that
//! changed since the split stops the call before any write (the journal refuses to publish).

use super::apply::{Step, finish, put, write};
use super::receipt;
use crate::files;
use crate::memories::{Outcome, writable_store};
use crate::platform::file_journal::{Change, FileJournal};
use std::path::Path;

fn changes(root: &Path, receipt: &receipt::Receipt) -> Vec<Change> {
    let mut all: Vec<Change> = receipt
        .members
        .iter()
        .map(|m| Change {
            path: root.join(&m.rel),
            original: m.after.clone(),
            after: m.original.clone(),
        })
        .collect();
    all.push(Change {
        path: receipt.path.clone(),
        original: Some(receipt.bytes.clone()),
        after: Some(receipt.undone_text()),
    });
    all
}

fn locked(root: &Path, journal: &FileJournal, group: &str) -> Step {
    match journal.pending() {
        Err(_) => return Step::Defer("a journal path Python refuses"),
        Ok(true) => return Step::stop("split recovery is pending"),
        Ok(false) => {}
    }
    let found = match receipt::read(root, group) {
        Ok(found) => found,
        Err(why) => return Step::stop(&why),
    };
    if !found.applied() {
        return Step::stop(&format!("split group {group} is already undone"));
    }
    let all = changes(root, &found);
    write(root, journal, &all, &|path, data| put(root, path, data))
}

/// The answer of `--undo GROUP` for the store at `store`.
#[must_use]
pub fn undo(store: Option<&Path>, group: &str) -> Outcome {
    let root = match writable_store(store) {
        Ok(root) => files::resolve(root),
        Err(outcome) => return outcome,
    };
    finish(&root, "undone", |journal| locked(&root, journal, group))
}
