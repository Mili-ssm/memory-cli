//! Mirrors `memory_cli/core/store_history/commit.py` (`_commit`, `_stage`, `_hold_back`, `_commit_staged`,
//! `commit_if_changed`) for a call the caller has already checked is one this port answers: a validator (`validate`)
//! the caller knows can judge the store, names that are text. A stopped merge is finished or rolled back first
//! (`merge_apply`), as Python does.
//!
//! The sequence of git calls, the lock, the files under `.git` and the error texts are Python's. The decisions
//! are pure functions (`failing`, `rename_sources`, `held_list`); git runs through the [`Runner`] seam.

mod plan;

use super::git_run::{self, GitError, Runner};
use super::merge_apply::Ctx;
use crate::files;
use crate::platform::store_write::CURATION_LOG;
use crate::platform::{files as platform_files, locks};
use crate::py;
use plan::{exclude_args, failing, held_list, is_ignored_tmp, rename_sources};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

pub const LOCK_NAME: &str = "mem-commit.lock";
pub const HELD_NAME: &str = "mem-held-back";
pub const FAILED_NAME: &str = "mem-commit-failed";
pub const IN_PROGRESS_TEXT: &str =
    "a merge or rebase is in progress: finish or abort it, then run mem history commit";
/// `store_limits.MAX_FILE_BYTES`: a larger file is never staged.
const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
const STALE_LOCK_SECONDS: f64 = 600.0;
/// `store_limits.LOCAL_DIRS`: the folders `.gitignore` keeps out of git.
pub const LOCAL_DIRS: [&str; 7] = [
    "__pycache__",
    ".venv",
    "target",
    "node_modules",
    ".pytest_cache",
    ".sources",
    ".playwright-mcp",
];
/// No Python text exists for this case (Python can judge every store): the reason says what happened.
pub const UNJUDGEABLE_TEXT: &str = "check could not judge the store: nothing committed";
const IN_PROGRESS_MARKERS: [&str; 5] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge",
    "rebase-apply",
];

/// `_history_message`: `<label> YYYY-MM-DD HH:MM: 2 files`, `stamp` being the local time of the call.
fn counted_message(label: &str, stamp: &str, files: usize) -> String {
    let noun = if files == 1 { "file" } else { "files" };
    format!("{label} {stamp}: {files} {noun}")
}

/// `_history_message` for a manual commit: `manual commit YYYY-MM-DD HH:MM: 2 files`.
#[must_use]
pub fn manual_message(stamp: &str, files: usize) -> String {
    counted_message("manual commit", stamp, files)
}

/// `_history_message` for the session hook: `session start YYYY-MM-DD HH:MM: 2 files` (`point` is `start` or `end`).
#[must_use]
pub fn session_message(point: &str, stamp: &str, files: usize) -> String {
    counted_message(&format!("session {point}"), stamp, files)
}

/// `datetime.datetime.now()` as `%Y-%m-%d %H:%M`: the local time, not pinned by `MEM_TEST_CLOCK`.
#[must_use]
pub fn local_stamp() -> String {
    jiff::Zoned::now().strftime("%Y-%m-%d %H:%M").to_string()
}

/// What a call needs besides the store.
pub struct Request<'a> {
    pub store: &'a Path,
    /// The message, from the number of files the commit holds.
    pub message: &'a dyn Fn(usize) -> String,
    /// The validator: the paths `mem check` on the working tree finds a problem in, `None` when it cannot judge the
    /// store. Called after the staging, as Python's validator is, so a note written before `git add` is checked.
    /// `None`: no gate, nothing held back and no list of held files written (`mem history init`).
    pub validate: Option<&'a dyn Fn() -> Option<Vec<String>>>,
    /// How long the commit lock may stay busy (`LOCK_WAIT`, read at call time).
    pub lock_wait: Duration,
    /// `time.time()` as seconds since the epoch, for the age of a left-over `index.lock`.
    pub now: f64,
    /// The folder of the memory write lock, taken while a stopped merge is finished (`None`: no such folder, which
    /// the caller has handed over before any marker could matter).
    pub state: Option<&'a Path>,
}

/// What a call did, in the order Python reports it: the warnings (not failures), then at most one failure.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub commit: Option<String>,
    /// The paths this run held back for failing the validator.
    pub held: Vec<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

/// `_oversized`: the files over the size limit outside the ignored folders, as paths relative to the store with `/`;
/// `None` when the tree holds a name that is not text: Python stops on such a name when it decodes git's list, so
/// the caller hands the call to it.
#[must_use]
pub fn oversized(store: &Path) -> Option<Vec<String>> {
    let mut found = Vec::new();
    walk(store, store, &mut found)?;
    Some(found)
}

fn walk(store: &Path, dir: &Path, found: &mut Vec<String>) -> Option<()> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Some(()); // os.walk ignores a folder it cannot list
    };
    let in_research = dir.parent() == Some(&store.join("research"));
    for entry in entries.flatten() {
        let name = entry.file_name().into_string().ok()?;
        let path = entry.path();
        let is_link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        let is_folder = if is_link {
            fs::metadata(&path).is_ok_and(|meta| meta.is_dir())
        } else {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
        };
        if is_folder {
            let skipped = name == ".git"
                || LOCAL_DIRS.contains(&name.as_str())
                || (in_research && name == "data");
            if !skipped && !is_link {
                walk(store, &path, found)?;
            }
        } else if name != CURATION_LOG && !is_ignored_tmp(&name, cfg!(windows)) {
            let big = fs::symlink_metadata(&path).is_ok_and(|meta| meta.len() > MAX_FILE_BYTES);
            if big {
                let rel = path.strip_prefix(store).ok()?;
                let parts: Option<Vec<&str>> = rel.iter().map(|part| part.to_str()).collect();
                found.push(parts?.join("/"));
            }
        }
    }
    Some(())
}

/// `integration_marker`: git left a stopped merge, rebase, cherry-pick or revert in the store.
pub(super) fn integration_marker(git_dir: &Path) -> bool {
    IN_PROGRESS_MARKERS
        .iter()
        .any(|name| git_dir.join(name).exists())
}

pub(super) fn lock(git_dir: &Path, wait: Duration) -> Result<fs::File, GitError> {
    let path = git_dir.join(LOCK_NAME);
    let failed = |error: &std::io::Error| {
        GitError(format!("lock: {}", files::io_error(&path, error).message))
    };
    let file = locks::open_lock(&path, 0o644).map_err(|error| failed(&error))?;
    let deadline = Instant::now() + wait;
    loop {
        match locks::try_lock(&file, false) {
            Ok(()) => return Ok(file),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    locks::release(file);
                    return Err(GitError("the commit lock stayed busy for 10 s".to_owned()));
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(failed(&error)),
        }
    }
}

/// `_drop_stale_index_lock`: an `index.lock` older than the longest git call is left over.
pub(super) fn drop_stale_index_lock(git_dir: &Path, now: f64) {
    let lock = git_dir.join("index.lock");
    let Ok(modified) = fs::metadata(&lock).and_then(|meta| meta.modified()) else {
        return;
    };
    let mtime = modified.duration_since(SystemTime::UNIX_EPOCH).map_or_else(
        |before| -before.duration().as_secs_f64(),
        |d| d.as_secs_f64(),
    );
    if now - mtime > STALE_LOCK_SECONDS {
        let _ = fs::remove_file(&lock);
    }
}

fn names(output: &str) -> Vec<String> {
    output
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `_hold_back`: unstage the files that fail the validator and any that a writer changed while this ran; the
/// first group is returned.
///
/// The caller judged the store natively before any effect, so `validate` answering `None` here means a writer
/// changed it since (a file only Python could judge). The call can no longer be handed over: committing unchecked
/// is the one thing Python never does, so it stops with an error and leaves the staged files for the next run.
fn hold_back(
    runner: &dyn Runner,
    validate: &dyn Fn() -> Option<Vec<String>>,
) -> Result<Vec<String>, GitError> {
    let staged = names(&git_run::git(
        runner,
        &["diff", "--cached", "--name-only", "-z", "--diff-filter=d"],
    )?);
    if staged.is_empty() {
        return Ok(Vec::new());
    }
    let bad = validate().ok_or_else(|| GitError(UNJUDGEABLE_TEXT.to_owned()))?;
    let failed = failing(&staged, &bad);
    // writers do not take the commit lock: a file that differs from the index now changed after it was staged
    let mut diff = vec!["diff", "--name-only", "-z", "--"];
    diff.extend(staged.iter().map(String::as_str));
    let changed = names(&git_run::git(runner, &diff)?);
    let held = held_list(&failed, &changed);
    if !held.is_empty() {
        let renames = git_run::git(runner, &["diff", "--cached", "-M", "--name-status", "-z"])?;
        let sources = rename_sources(&renames, &held);
        let mut reset = vec!["reset", "-q", "--"];
        reset.extend(held.iter().map(String::as_str));
        reset.extend(sources.iter().map(String::as_str));
        git_run::git(runner, &reset)?;
    }
    let mut failed = failed;
    failed.sort();
    failed.dedup();
    Ok(failed)
}

/// `_replace_held`: replace the list in one step, a reader sees the old list or the new one.
fn replace_held(path: &Path, held: &[String]) -> std::io::Result<()> {
    if held.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    let folder = path.parent().unwrap_or(Path::new("."));
    let (mut file, temp) = tempfile::Builder::new()
        .prefix(&format!("{HELD_NAME}."))
        .tempfile_in(folder)?
        .into_parts();
    file.write_all(held_text(held).as_bytes())?;
    drop(file);
    platform_files::replace(&temp, path)?;
    let _ = temp.keep();
    Ok(())
}

fn held_text(held: &[String]) -> String {
    held.iter().fold(String::new(), |mut text, path| {
        text.push_str(path);
        text.push('\n');
        text
    })
}

fn stage(
    runner: &dyn Runner,
    store: &Path,
    request: &Request,
    report: &mut Report,
) -> Result<(), GitError> {
    let big = oversized(store).unwrap_or_default();
    let mut add = vec!["add", "-A", "--", "."];
    let pathspecs = exclude_args(&big);
    add.extend(pathspecs.iter().map(String::as_str));
    git_run::git(runner, &add)?;
    let Some(validate) = request.validate else {
        return Ok(());
    };
    let held = hold_back(runner, validate)?;
    report.held.clone_from(&held);
    // only after the gate ran, so a reader never sees a list this run has not decided yet
    let path = store.join(".git").join(HELD_NAME);
    if let Err(error) = replace_held(&path, &held) {
        report.warnings.push(format!(
            "held-back list: {}",
            files::io_error(&path, &error).message
        ));
    }
    Ok(())
}

/// `_commit_staged`: the short id of the commit, or `None` when nothing is staged.
fn commit_staged(
    runner: &dyn Runner,
    message: &dyn Fn(usize) -> String,
) -> Result<Option<String>, GitError> {
    let staged = git_run::raw(runner, &["diff", "--cached", "--quiet"])?;
    if staged.code == 0 {
        return Ok(None);
    }
    if staged.code != 1 {
        let (_, stderr) = git_run::output_text(&staged);
        let detail = py::strip(&stderr);
        return Err(GitError(format!(
            "git diff failed: {}",
            if detail.is_empty() {
                format!("exit {}", staged.code)
            } else {
                detail.to_owned()
            }
        )));
    }
    let listed = git_run::git(runner, &["diff", "--cached", "--name-only"])?;
    git_run::commit(runner, &message(py::line_count(&listed)))?;
    let id = git_run::git(runner, &["rev-parse", "--short", "HEAD"])?;
    Ok(Some(py::strip(&id).to_owned()))
}

fn locked(
    runner: &dyn Runner,
    request: &Request,
    report: &mut Report,
) -> Result<Option<String>, GitError> {
    let git_dir = request.store.join(".git");
    if integration_marker(&git_dir)
        || !py::strip(&git_run::git(runner, &["ls-files", "-u"])?).is_empty()
    {
        return Err(GitError(IN_PROGRESS_TEXT.to_owned())); // never commit blind
    }
    drop_stale_index_lock(&git_dir, request.now); // before the recovery and the staging: both need the index
    Ctx {
        runner,
        store: request.store,
        state: request.state,
    }
    .finish_interrupted()
    .map_err(|stop| GitError(stop.text()))?;
    stage(runner, request.store, request, report)?;
    commit_staged(runner, request.message)
}

/// `commit_if_changed` without the push: stage everything and commit.
#[must_use]
pub fn commit_if_changed(runner: &dyn Runner, request: &Request) -> Report {
    let mut report = Report::default();
    let git_dir: PathBuf = request.store.join(".git");
    let outcome = match lock(&git_dir, request.lock_wait) {
        Ok(file) => {
            let outcome = locked(runner, request, &mut report);
            locks::release(file);
            outcome
        }
        Err(error) => Err(error),
    };
    match outcome {
        Ok(commit) => report.commit = commit,
        Err(GitError(reason)) => report.error = Some(reason),
    }
    report
}

#[cfg(test)]
mod tests;
