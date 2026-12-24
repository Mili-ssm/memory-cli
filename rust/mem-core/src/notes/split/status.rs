//! `split_status`: whether a split is pending recovery and which groups can be undone.
//!
//! Python takes a shared lock on `.split-recovery/run.lock` when that file exists and reads, never makes, anything.
//! A held lock, a receipt that does not check, a link on the recovery path and a lock that cannot be opened are
//! refused.

use super::candidate::json_list;
use super::receipt::{self, HISTORY};
use super::{no_links, reply};
use crate::files;
use crate::memories::{Outcome, done};
use crate::platform::files::{OpenFlags, open_nofollow};
use crate::platform::locks;
use std::io::ErrorKind;
use std::path::Path;

use crate::platform::store_write::SPLIT_FOLDER as RECOVERY;

fn state(pending: bool, groups: &[String]) -> Outcome {
    reply(&format!(
        "{{\"pending\": {pending}, \"groups\": {}}}",
        json_list(groups.iter().map(String::as_str))
    ))
}

/// The stems of the `*.json` files of the history folder, sorted; no folder holds none.
fn receipts(root: &Path) -> Result<Vec<String>, String> {
    let folder = root.join(HISTORY);
    if files::is_link(&folder) {
        return Err(format!("{} is a symlink", folder.display()));
    }
    if !files::is_dir(&folder) {
        return Ok(Vec::new());
    }
    let failed = |error: std::io::Error| files::io_error(&folder, &error).message;
    let mut stems = Vec::new();
    for entry in std::fs::read_dir(&folder).map_err(failed)? {
        let name = entry.map_err(failed)?.file_name();
        if let Some(stem) = name.to_string_lossy().strip_suffix(".json") {
            stems.push(stem.to_owned());
        }
    }
    stems.sort();
    Ok(stems)
}

/// The groups whose receipt says applied; every receipt is checked.
fn applied(root: &Path) -> Result<Vec<String>, String> {
    let mut groups = Vec::new();
    for group in receipts(root)? {
        if receipt::read(root, &group)?.applied() {
            groups.push(group);
        }
    }
    Ok(groups)
}

fn refused(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// The answer of `--status` for the store at `store`.
#[must_use]
pub fn status(store: &Path) -> Outcome {
    let root = &files::resolve(store);
    let links_free =
        no_links(root, &[RECOVERY, "run.lock"]) && no_links(root, &[RECOVERY, "journal.json"]);
    if !links_free {
        return refused(&format!(
            "{RECOVERY} or a file in it is a link: replace it with a regular one"
        ));
    }
    let lock = match open_nofollow(&root.join(RECOVERY).join("run.lock"), OpenFlags::READ) {
        Ok(lock) => lock,
        Err(error) if error.kind() == ErrorKind::NotFound => return state(false, &[]),
        Err(error) => return refused(&format!("cannot open {RECOVERY}/run.lock: {error}")),
    };
    if let Err(error) = locks::try_lock(&lock, true) {
        locks::release(lock);
        return if error.kind() == ErrorKind::WouldBlock {
            refused("another file operation or recovery is running")
        } else {
            refused(&format!("cannot lock {RECOVERY}/run.lock: {error}"))
        };
    }
    let answer = if root.join(RECOVERY).join("journal.json").exists() {
        state(true, &[])
    } else {
        match applied(root) {
            Ok(groups) => state(false, &groups),
            Err(why) => refused(&why),
        }
    };
    locks::release(lock);
    answer
}
