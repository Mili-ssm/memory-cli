//! `split_status`: whether a split is pending recovery and which groups can be undone.
//!
//! Python takes a shared lock on `.split-recovery/run.lock` when that file exists and reads, never makes, anything.
//! Native for a store with no split history: no lock file, or a lock nobody holds with no journal and no receipt.
//! A receipt (`.split-history/*.json`, checked field by field in Python) and a held lock go to Python.

use super::{no_links, reply};
use crate::files;
use crate::memories::Outcome;
use crate::platform::files::{OpenFlags, open_nofollow};
use crate::platform::locks;
use std::io::ErrorKind;
use std::path::Path;

const RECOVERY: &str = ".split-recovery";
const HISTORY: &str = ".split-history";

fn state(pending: bool) -> Outcome {
    reply(&format!("{{\"pending\": {pending}, \"groups\": []}}"))
}

/// Whether the folder holds a name that ends in `.json` (Python's `glob("*.json")`); `None` when it cannot say.
fn holds_receipt(folder: &Path) -> Option<bool> {
    if std::fs::symlink_metadata(folder).is_err() {
        return Some(false);
    }
    if !files::is_dir(folder) {
        return Some(false);
    }
    let mut found = false;
    for entry in std::fs::read_dir(folder).ok()? {
        found |= entry
            .ok()?
            .file_name()
            .as_encoded_bytes()
            .ends_with(b".json");
    }
    Some(found)
}

/// The answer of `--status` for the store at `store`.
#[must_use]
pub fn status(store: &Path) -> Outcome {
    let root = &files::resolve(store);
    let links_free = no_links(root, &[RECOVERY, "run.lock"])
        && no_links(root, &[RECOVERY, "journal.json"])
        && no_links(root, &[HISTORY]);
    if !links_free {
        return Outcome::Defer("a link on the recovery path".to_owned());
    }
    let lock = match open_nofollow(&root.join(RECOVERY).join("run.lock"), OpenFlags::READ) {
        Ok(lock) => lock,
        Err(error) if error.kind() == ErrorKind::NotFound => return state(false),
        Err(_) => return Outcome::Defer("a lock Python words itself".to_owned()),
    };
    if locks::try_lock(&lock, true).is_err() {
        locks::release(lock);
        return Outcome::Defer("a lock held or refused".to_owned());
    }
    let answer = if root.join(RECOVERY).join("journal.json").exists() {
        state(true)
    } else {
        match holds_receipt(&root.join(HISTORY)) {
            Some(false) => state(false),
            _ => Outcome::Defer("receipts to check".to_owned()),
        }
    };
    locks::release(lock);
    answer
}
