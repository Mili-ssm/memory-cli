//! Mirrors `memory_cli/commands/admin.py` (`cmd_history`, `_history_commit`, `common._commit_points` without the
//! push).
//!
//! `mem [--root ROOT] history commit [-m TEXT]`, native for a store that is a git repository whose commit this
//! port can finish as Python does. Everything else goes to `mem-py` unchanged, before any side effect: `--hook`,
//! `--point`, `--detached`, `-n`, `=` forms and abbreviations, a store that is not a repository (or whose `.git`
//! is a file), a store listed for push (a `push` config file exists), a stopped merge recovery marker
//! (`mem-merging`), a store without `mem-store.yaml` or one `mem check` cannot judge, a name in the tree that is
//! not text, no git on `PATH`.
//!
//! `mem check` runs here once, before the lock, only to decide native or deferred: a store it cannot judge must be
//! handed over before the lock is taken. The validation that holds files back runs again after the staging (the
//! engine calls it), where Python's does, so a note written in between is checked too.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::notes::check;
use mem_core::store_history::commit::{
    FAILED_NAME, IN_PROGRESS_TEXT, Report, Request, commit_if_changed, local_stamp, manual_message,
    oversized,
};
use mem_core::store_history::git_run::Process;
use mem_core::usage::{self, Json};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LOCK_WAIT: Duration = Duration::from_secs(10);

/// What the words after `history` ask: `commit` with the `-m` text (empty without one, which Python treats alike:
/// an empty message is the default one), or `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<&str> {
    match rest {
        [commit] if commit == "commit" => Some(""),
        [commit, flag, text] if commit == "commit" && flag == "-m" => {
            text.to_str().filter(|text| !text.starts_with('-'))
        }
        _ => None,
    }
}

fn absent(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// The git runner, once the call is one this port answers; `None` when Python must answer it.
fn decide(root: &Path, env: &Env) -> Option<Process> {
    let git_dir = root.join(".git");
    let pushed = config::config_dir(env).is_none_or(|dir| !absent(&dir.join("push")));
    let lock_is_link = std::fs::symlink_metadata(git_dir.join("mem-commit.lock"))
        .is_ok_and(|meta| meta.file_type().is_symlink());
    let ready = root.is_dir()
        && git_dir.is_dir()
        && !pushed
        && !lock_is_link
        && absent(&git_dir.join("mem-merging"))
        && root.join(config::STORE_MARKER).is_file();
    if !ready {
        return None;
    }
    let runner = Process::new(root.to_path_buf())?;
    oversized(root)?;
    check(root).ok()?; // only whether the store can be judged natively; the result is not used
    Some(runner)
}

/// `invalid_changed`'s `check(store)`: the paths with a problem now; `None` when the store cannot be judged.
fn problems(root: &Path) -> Option<Vec<String>> {
    let found = check(root).ok()?;
    Some(found.into_iter().map(|problem| problem.path).collect())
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

/// What the call prints and its exit code once the commit ran, after the usage lines of the warnings and the failure.
fn finish(root: &Path, env: &Env, report: &Report) -> (String, String, i32) {
    let mut stderr = String::new();
    for warning in &report.warnings {
        let _ = writeln!(stderr, "mem: history: {warning}");
        log_line(root, env, "warning", warning);
    }
    if let Some(reason) = &report.error {
        let _ = writeln!(stderr, "mem: history: {reason}");
        log_line(root, env, "error", reason);
    }
    // a stopped merge has its own session-start line: not a failure to remember
    if report
        .error
        .as_deref()
        .is_none_or(|reason| reason == IN_PROGRESS_TEXT)
    {
        let _ = std::fs::remove_file(root.join(".git").join(FAILED_NAME));
    }
    if report.error.is_none() {
        for path in &report.held {
            let _ = writeln!(stderr, "held back: {path}");
        }
    }
    let commit = report.commit.as_deref().unwrap_or("nothing to commit");
    (
        format!("{commit}\n"),
        stderr,
        i32::from(report.error.is_some()),
    )
}

/// `time.time()`: the real clock, which `MEM_TEST_CLOCK` does not pin for the age of a left-over `index.lock`.
fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

/// Runs `mem history commit` and returns its exit code; `None` when the call is not one this binary handles by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["history"])?;
    let text = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root: PathBuf = config::resolve_store(root_arg, &env).ok()??;
    let runner = decide(&root, &env)?;
    let stamp = local_stamp();
    let message = |files: usize| {
        if text.is_empty() {
            manual_message(&stamp, files)
        } else {
            text.to_owned()
        }
    };
    let report = commit_if_changed(
        &runner,
        &Request {
            store: &root,
            message: &message,
            validate: &|| problems(&root),
            lock_wait: LOCK_WAIT,
            now: unix_now(),
        },
    );
    let (stdout, stderr, code) = finish(&root, &env, &report);
    Some(
        cli::emit(stdout.as_bytes(), stderr.as_bytes())
            .err()
            .unwrap_or(code),
    )
}

#[cfg(test)]
mod tests;
