//! The store lines of the session start text (`session/notices.py::store_due_lines`): files held back from the last
//! history commit, the sync state and the notes past their review date. File reads only, never a git call.
//!
//! Python keeps the day's due count in the data folder and writes it on a miss; this port never writes, so a miss is
//! [`Unsupported`] and the command goes to Python.

use super::Unsupported;
use super::status::{parse, read_text, unsupported};
use crate::config::{Env, config_dir};
use crate::files::resolve;
use crate::notes::due_counts;
use crate::py::{is_space, splitlines, strip};
use serde_json::Value;
use std::path::Path;
use std::time::UNIX_EPOCH;

const DUE_CACHE_NAME: &str = "due-counts.json";
const REASON_CAP: usize = 200;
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
        let words: Vec<&str> = text.split(is_space).filter(|w| !w.is_empty()).collect();
        let joined: String = words.join(" ").chars().take(REASON_CAP).collect();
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
    if env.get_exact("MEM_SANDBOX") == Some("1") {
        return false;
    }
    let here = resolve(store);
    let Some(text) = config_dir(env).and_then(|dir| read_text(&dir.join("push"))) else {
        return false;
    };
    splitlines(&text)
        .into_iter()
        .any(|line| Path::new(strip(line)).as_os_str() == here.as_os_str())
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

/// `_cached`: today's counts kept for `key`, `None` on anything Python does not take as a hit.
fn cached(cache: &Path, key: &str, today: &str) -> Result<Option<(i64, i64)>, Unsupported> {
    let Some(text) = read_text(cache) else {
        return Ok(None);
    };
    let Some(Value::Object(known)) = parse(&text)? else {
        return Ok(None);
    };
    let Some(Value::Object(hit)) = known.get(key) else {
        return Ok(None);
    };
    // `type(x) is int`: a boolean or a float is not a hit
    let count = |name: &str| match hit.get(name) {
        Some(Value::Number(n)) => n.as_i64(),
        _ => None,
    };
    let fresh = hit.get("date").and_then(Value::as_str) == Some(today);
    Ok(match (fresh, count("retests"), count("rereads")) {
        (true, Some(retests), Some(rereads)) => Some((retests, rereads)),
        _ => None,
    })
}

/// `cached_due_counts`: the day's counts from the cache, or counted without one when there is no data folder.
fn due_total(store: &Path, today: &str, data: Option<&Path>) -> Result<i128, Unsupported> {
    let Some(data) = data else {
        let (retests, rereads) = due_counts(store, today);
        return Ok(i128::try_from(retests + rereads).unwrap_or(i128::MAX));
    };
    let key = resolve(store);
    let key = key
        .to_str()
        .ok_or_else(|| unsupported("a store path that is not UTF-8"))?;
    match cached(&data.join(DUE_CACHE_NAME), key, today)? {
        Some((retests, rereads)) => Ok(i128::from(retests) + i128::from(rereads)),
        None => Err(unsupported(
            "the due-count cache is missing or stale: Python writes it",
        )),
    }
}

/// `store_due_lines`.
///
/// # Errors
/// [`Unsupported`] where Python would write the due cache.
pub(super) fn due_lines(
    store: &Path,
    today: &str,
    data: Option<&Path>,
    env: &Env,
    now: f64,
) -> Result<Vec<String>, Unsupported> {
    let git = store.join(".git");
    let mut lines = history_lines(&git);
    lines.extend(sync_lines(store, &git, env, now));
    let n = due_total(store, today, data)?;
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
    Ok(lines)
}
