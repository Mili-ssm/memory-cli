//! The store lines of the session start text (`session/notices.py::store_due_lines`): files held back from the last
//! history commit, the sync state and the notes past their review date. File reads only, never a git call.
//!
//! Python keeps the day's due count in the data folder and writes it on a miss. A miss here plans that write
//! ([`DueCache`], `keep.rs`) for the caller to perform once every decision of the command is made.

mod keep;

use super::Unsupported;
use super::status::{REASON_CAP, read_text};
use crate::config::Env;
use crate::files::resolve;
use crate::notes::due_counts;
use crate::py::json::value::PyValue;
use crate::py::squash;
pub use keep::DueCache;
use std::path::Path;
use std::time::UNIX_EPOCH;

const DUE_CACHE_NAME: &str = "due-counts.json";
const PENDING_SECONDS: f64 = 60.0;
const MARKERS: [&str; 5] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge",
    "rebase-apply",
];
const DIVERGED_LINE: &str = "History: this store and its remote changed the same file in ways mem cannot merge: merge by hand in the store folder (git merge), then run mem history commit.";
const STOPPED_LINE: &str = "History: a merge or rebase is stopped in the store: finish or abort it there (git status), then run mem history commit.";
const UNPUSHED_LINE: &str = "History: the store is not in step with its remote since the last attempt: run mem history commit, it prints the cause.";

/// `_history_lines`.
fn history_lines(git: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    let held = read_text(&git.join("mem-held-back"))
        .map_or(0, |text| text.split('\n').filter(|l| !l.is_empty()).count());
    if held > 0 {
        let noun = if held == 1 { "file" } else { "files" };
        lines.push(format!(
            "History: {held} changed {noun} held back from the last commit: run mem check."
        ));
    }
    if let Some(text) = read_text(&git.join("mem-commit-failed")) {
        let joined: String = squash(&text).chars().take(REASON_CAP).collect();
        let reason = if joined.is_empty() {
            "unknown"
        } else {
            &joined
        };
        lines.push(format!(
            "History: the last automatic commit failed ({reason}): run mem history commit to see more."
        ));
    }
    lines
}

/// `push_listed`: a line of the `push` config file equals the store's resolved path. Never in a sandbox.
fn push_listed(store: &Path, env: &Env) -> bool {
    crate::store_history::sync::push_listed(store, env)
}

/// Seconds since the epoch of a file's modification time.
fn modified(path: &Path) -> Option<f64> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs_f64(),
        Err(before) => -before.duration().as_secs_f64(),
    })
}

/// `_sync_lines`: a stopped merge or rebase, else (a store listed for sync) diverged, else not in step.
fn sync_lines(store: &Path, git: &Path, env: &Env, now: f64) -> Vec<String> {
    if MARKERS.iter().any(|name| git.join(name).exists()) {
        return vec![STOPPED_LINE.to_owned()];
    }
    if git.join("mem-diverged").exists() && push_listed(store, env) {
        return vec![DIVERGED_LINE.to_owned()];
    }
    let pending = modified(&git.join("mem-push-pending"))
        .is_some_and(|at| now - at > PENDING_SECONDS && push_listed(store, env));
    if pending {
        vec![UNPUSHED_LINE.to_owned()]
    } else {
        Vec::new()
    }
}

/// `_cached`: today's counts kept for `key`, `None` on anything Python does not take as a hit. A count of any size
/// the model holds is a hit, as Python's `type(x) is int` takes it.
fn cached(cache: &Path, key: &str, today: &str) -> Result<Option<(i128, i128)>, Unsupported> {
    let Some(known) = keep::read(cache)? else {
        return Ok(None);
    };
    let Some((_, hit @ PyValue::Dict(_))) = known.iter().rev().find(|(name, _)| name == key) else {
        return Ok(None);
    };
    // `type(x) is int`: a boolean or a float is not a hit
    let count = |name: &str| match hit.get(name) {
        Some(PyValue::Int(n)) => Some(*n),
        _ => None,
    };
    let fresh = hit.get("date").and_then(PyValue::as_text) == Some(today);
    Ok(match (fresh, count("retests"), count("rereads")) {
        (true, Some(retests), Some(rereads)) => Some((retests, rereads)),
        _ => None,
    })
}

/// `cached_due_counts`: the day's counts from the cache, or counted (and the write of the cache planned) on a miss;
/// counted without a cache when there is no data folder.
fn due_total(
    store: &Path,
    today: &str,
    data: Option<&Path>,
) -> Result<(i128, Option<DueCache>), Unsupported> {
    let total =
        |retests: usize, rereads: usize| i128::try_from(retests + rereads).unwrap_or(i128::MAX);
    let Some(data) = data else {
        let (retests, rereads) = due_counts(store, today);
        return Ok((total(retests, rereads), None));
    };
    let key = resolve(store);
    let key = key
        .to_str()
        .ok_or_else(|| Unsupported::new("a store path that is not UTF-8"))?;
    let file = data.join(DUE_CACHE_NAME);
    if let Some((retests, rereads)) = cached(&file, key, today)? {
        let sum = retests.checked_add(rereads);
        return sum
            .map(|n| (n, None))
            .ok_or_else(|| Unsupported::new("a due count whose sum needs more than 128 bits"));
    }
    let (retests, rereads) = due_counts(store, today);
    let write = keep::plan(&file, key, today, (retests, rereads))?;
    Ok((total(retests, rereads), Some(write)))
}

/// `store_due_lines`, with the due-count cache write Python makes on a miss (for the caller to perform).
///
/// # Errors
/// [`Unsupported`] where Python's cache file holds what this port does not rewrite.
pub(super) fn due_lines(
    store: &Path,
    today: &str,
    data: Option<&Path>,
    env: &Env,
    now: f64,
) -> Result<(Vec<String>, Option<DueCache>), Unsupported> {
    let git = store.join(".git");
    let mut lines = history_lines(&git);
    lines.extend(sync_lines(store, &git, env, now));
    let (n, write) = due_total(store, today, data)?;
    if n != 0 {
        let (verb, pronoun) = if n == 1 {
            ("note is", "its")
        } else {
            ("notes are", "their")
        };
        lines.push(format!(
            "Re-read due: {n} {verb} past {pronoun} review date: mem review."
        ));
    }
    Ok((lines, write))
}
