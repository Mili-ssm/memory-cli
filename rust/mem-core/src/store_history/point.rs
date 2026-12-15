//! The commit point of a command: `common._commit_points` of `memory_cli/commands/common.py`, shared by the commands
//! that end by committing the store (`mem history commit`, `mem curate --done`).
//!
//! Read, decide, write: [`decide`] and [`start_sync`] read the store, before any effect, and decide whether this port
//! can finish the call or Python must answer it; then [`commit_with`] and [`sync_after`] write (commit, sync), and
//! [`settle`] logs what happened and words it for stderr. The validator that holds files back is `mem check`, which sits above this module: the caller
//! passes it as a [`Judge`].

use super::commit::{
    FAILED_NAME, HELD_NAME, IN_PROGRESS_TEXT, LOCK_NAME, Report, Request, commit_if_changed,
    oversized,
};
use super::git_run::Process;
use super::merge_apply::MERGING_NAME;
use super::sync::{self, PUSHED, Start, Sync};
use crate::config::{self, Env};
use crate::files;
use crate::usage::{self, Json};
use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

/// `LOCK_WAIT`: how long the commit lock may stay busy.
pub const LOCK_WAIT: Duration = Duration::from_secs(10);

/// `invalid_changed`'s `check(store)`: the paths with a problem now; `None` when the store cannot be judged.
pub type Judge<'a> = &'a dyn Fn(&Path) -> Option<Vec<String>>;

/// What a command that commits brings: the validator and the clocks, which reach the code as parameters.
pub struct Commit<'a> {
    pub judge: Judge<'a>,
    /// `time.time()`, the real clock: the age of a left-over `index.lock` and of a curation log entry.
    pub now: Duration,
    /// The start of the commit point, from which the sync's budget runs.
    pub started: Instant,
}

fn absent(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// The git runner, once the store is one this port commits as Python does; the reason Python must answer otherwise.
///
/// # Errors
/// The reason for the hand-over; nothing was written.
pub fn decide(root: &Path, env: &Env, judge: Judge) -> Result<Process, &'static str> {
    // a stopped merge is finished or rolled back under the memory write lock, which needs its folder
    if !absent(&root.join(".git").join(MERGING_NAME)) && config::state_dir(env).is_none() {
        return Err("a stopped merge with no state folder to lock in");
    }
    // a failed lock prints a path under the store as `Path::display` does: pathlib's text only for a path already in
    // its form (`./s`, `s//x`, `C:/s` are not). On Windows, where pathlib turns every `/` into `\`, a store given
    // with `/` hands over only where the lock is known to fail (`.git` not a folder, the lock a link): any other
    // failure there (a lock that is a folder, no write access) still prints the `Path::display` text.
    let git_dir = root.join(".git");
    let lock_fails = !git_dir.is_dir()
        || std::fs::symlink_metadata(git_dir.join(LOCK_NAME))
            .is_ok_and(|meta| meta.file_type().is_symlink());
    if (lock_fails || !cfg!(windows)) && files::path_text(root).as_deref() != root.to_str() {
        return Err("a store path Python prints in another form");
    }
    let runner = Process::new(root.to_path_buf()).ok_or("a commit without git on PATH")?;
    oversized(root).ok_or("a name in the tree that is not text")?;
    // only whether the store can be judged natively; the result is not used
    judge(root).ok_or("a store `mem check` cannot judge")?;
    Ok(runner)
}

/// The sync's read side, before the commit and before any other effect: `None` for a store that syncs nothing, the
/// reason when Python must answer. `budget_start` is the start of the commit point (the sync's budget runs from it).
///
/// # Errors
/// The reason for the hand-over; nothing was written.
pub fn start_sync<'a>(
    root: &Path,
    env: &Env,
    runner: &'a Process,
    budget_start: Instant,
) -> Result<Option<Sync<'a>>, &'static str> {
    match sync::start(root, env, runner, budget_start) {
        Start::Skip => Ok(None),
        Start::Handover(why) => Err(why),
        Start::Ready(sync) => Ok(Some(sync)),
    }
}

/// `commit_if_changed` with the validator of the call; `now` is `time.time()`, the real clock, which
/// `MEM_TEST_CLOCK` does not pin for the age of a left-over `index.lock`.
pub fn commit_with(
    root: &Path,
    env: &Env,
    runner: &Process,
    judge: Judge,
    now: f64,
    message: &dyn Fn(usize) -> String,
) -> Report {
    let state = config::state_dir(env);
    commit_if_changed(
        runner,
        &Request {
            store: root,
            message,
            validate: Some(&|| judge(root)),
            lock_wait: LOCK_WAIT,
            now,
            state: state.as_deref(),
        },
    )
}

/// `_commit_points`' `_push_after`: the sync runs after the commit, but not after a merge or rebase it found in
/// progress (one line only). The word of the sync, `None` when nothing was done.
#[must_use]
pub fn sync_after(sync: Option<Sync>, report: &Report) -> Option<&'static str> {
    if report.error.as_deref() == Some(IN_PROGRESS_TEXT) {
        return None;
    }
    sync?.finish()
}

fn log_line(root: &Path, env: &Env, kind: &str, reason: &str) {
    let cwd = std::env::current_dir().ok();
    usage::log_usage(
        Some(root),
        &[
            ("cmd", Json::Str("history".to_owned())),
            (kind, Json::Str(reason.to_owned())),
        ],
        env,
        &usage::utc_stamp(env),
        cwd.as_deref(),
    );
}

/// The usage lines of the warnings and the failure, then the push word, in the order Python logs them (the hook logs
/// them too, silently).
pub fn log_report(root: &Path, env: &Env, report: &Report, push: Option<&str>) {
    for warning in &report.warnings {
        log_line(root, env, "warning", warning);
    }
    if let Some(reason) = &report.error {
        log_line(root, env, "error", reason);
    }
    if let Some(word) = push.filter(|word| *word != PUSHED) {
        log_line(root, env, "warning", &format!("push {word}"));
        if let Some(note) = held_note(root, word) {
            log_line(root, env, "warning", &note);
        }
    }
}

/// `_push_after`: a busy merge names the files held back, which may be what blocked it.
fn held_note(root: &Path, word: &str) -> Option<String> {
    if word != "busy" {
        return None;
    }
    let text = std::fs::read(root.join(".git").join(HELD_NAME)).ok()?;
    let held: Vec<&str> = std::str::from_utf8(&text)
        .ok()?
        .split('\n')
        .filter(|line| !line.is_empty())
        .collect();
    (!held.is_empty()).then(|| format!("held back: {}", held.join(", ")))
}

/// What a call that is not silent prints on stderr once the commit ran: the warnings, the failure and the word of
/// a push that failed.
/// Logs them too, and forgets the reason of an older failure unless this one is a failure to remember (a stopped
/// merge has its own session-start line).
#[must_use]
pub fn settle(root: &Path, env: &Env, report: &Report, push: Option<&str>) -> String {
    let mut stderr = String::new();
    for warning in &report.warnings {
        let _ = writeln!(stderr, "mem: history: {warning}");
    }
    if let Some(reason) = &report.error {
        let _ = writeln!(stderr, "mem: history: {reason}");
    }
    // a sync that pushed is no warning: `mem history commit` says it itself, a curation pass does not
    if let Some(word) = push.filter(|word| *word != PUSHED) {
        let _ = writeln!(stderr, "mem: history: push {word}");
        if let Some(note) = held_note(root, word) {
            let _ = writeln!(stderr, "mem: history: {note}");
        }
    }
    log_report(root, env, report, push);
    if report
        .error
        .as_deref()
        .is_none_or(|reason| reason == IN_PROGRESS_TEXT)
    {
        let _ = std::fs::remove_file(root.join(".git").join(FAILED_NAME));
    }
    stderr
}
