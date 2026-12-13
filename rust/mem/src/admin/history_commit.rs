//! Mirrors `memory_cli/commands/admin.py` (`cmd_history`, `_history_commit`, `common._commit_points`).
//!
//! `mem [--root ROOT] history commit [-m TEXT] [--hook [--detached] [--point start|end]]`, native for a store that
//! is a git repository whose commit this port can finish as Python does (`hook.rs`: the session hook's form).
//! Everything else goes to `mem-py` unchanged, before any side effect: `-n`, `=` forms and abbreviations,
//! `--point` or `--detached` without `--hook`, a store that is not a repository (or whose `.git` is a file; the hook
//! form is silent there, but Python says so), a stopped-merge marker with no state folder to take the write lock in, a store without
//! `mem-store.yaml` or one `mem check` cannot judge, a name in the tree that is not text, no git on `PATH`.
//!
//! A store listed in the `push` config file is synced after the commit (`mem_core::store_history::sync`): the
//! merge of an upstream that is ahead, the push, or a word for why not (`mem: history: push <word>`; `busy` also
//! lists the files held back). A stopped merge (`mem-merging`) is finished or rolled back before the staging. A sync
//! that finds a merge or rebase in progress, or that has no state folder for the merge's write lock, is Python's:
//! `sync::start` reads all that before the commit and hands the call over before anything is written. A clock pin or a `MEM_REQUIRE_PROTOCOL` Python
//! refuses is answered before any command runs (`mem::protocol::preflight`).
//!
//! `mem check` runs here once, before the lock, only to decide native or deferred: a store it cannot judge must be
//! handed over before the lock is taken. The validation that holds files back runs again after the staging (the
//! engine calls it), where Python's does, so a note written in between is checked too.

mod hook;

use self::hook::Hook;
use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::Deferral;
use mem_core::notes::check;
use mem_core::store_history::commit::{
    FAILED_NAME, HELD_NAME, IN_PROGRESS_TEXT, Report, Request, commit_if_changed, local_stamp,
    manual_message, oversized, session_message,
};
use mem_core::store_history::git_run::Process;
use mem_core::store_history::merge_apply::MERGING_NAME;
use mem_core::store_history::sync::{self, PUSHED, Start, Sync};
use mem_core::usage::{self, Json};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LOCK_WAIT: Duration = Duration::from_secs(10);

/// What the words after `history` ask: `commit` with the `-m` text (empty without one, which Python treats alike:
/// an empty message is the default one) and, for the session hook, `--hook` with its `--point` and `--detached`.
#[derive(Debug, PartialEq, Eq)]
struct Asked<'a> {
    text: &'a str,
    hook: Option<Hook>,
}

/// `None` for any other shape: a repeated or abbreviated option, `=` forms, `--point` or `--detached` without
/// `--hook` (argparse accepts them and ignores them), a point that is not `start` or `end`, a text that looks like an
/// option, stray words.
fn parse(rest: &[OsString]) -> Option<Asked<'_>> {
    let (commit, options) = rest.split_first()?;
    if commit != "commit" {
        return None;
    }
    let (mut text, mut hook, mut point, mut detached) = (None, false, None, false);
    let mut words = options.iter();
    while let Some(word) = words.next() {
        match word.to_str()? {
            "-m" if text.is_none() => {
                text = Some(
                    words
                        .next()?
                        .to_str()
                        .filter(|text| !text.starts_with('-'))?,
                );
            }
            "--hook" if !hook => hook = true,
            "--detached" if !detached => detached = true,
            "--point" if point.is_none() => {
                point = Some(match words.next()?.to_str()? {
                    "start" => "start",
                    "end" => "end",
                    _ => return None,
                });
            }
            _ => return None,
        }
    }
    if !hook && (point.is_some() || detached) {
        return None;
    }
    Some(Asked {
        text: text.unwrap_or(""),
        hook: hook.then(|| Hook {
            point: point.unwrap_or("end"),
            detached,
        }),
    })
}

fn absent(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// The git runner, once the call is one this port answers; `None` when Python must answer it.
fn decide(root: &Path, env: &Env) -> Option<Process> {
    let git_dir = root.join(".git");
    let lock_is_link = std::fs::symlink_metadata(git_dir.join("mem-commit.lock"))
        .is_ok_and(|meta| meta.file_type().is_symlink());
    let ready = root.is_dir()
        && git_dir.is_dir()
        && !lock_is_link
        // a stopped merge is finished or rolled back under the memory write lock, which needs its folder
        && (absent(&git_dir.join(MERGING_NAME)) || config::state_dir(env).is_some())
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

/// The usage lines of the warnings and the failure, then the push word, in the order Python logs them (the hook logs
/// them too, silently).
fn log_report(root: &Path, env: &Env, report: &Report, push: Option<&str>) {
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

/// What the call prints and its exit code once the commit ran, after the usage lines of the warnings and the failure.
fn finish(root: &Path, env: &Env, report: &Report, push: Option<&str>) -> (String, String, i32) {
    let mut stderr = String::new();
    for warning in &report.warnings {
        let _ = writeln!(stderr, "mem: history: {warning}");
    }
    if let Some(reason) = &report.error {
        let _ = writeln!(stderr, "mem: history: {reason}");
    }
    match push {
        Some(PUSHED) => {
            let _ = writeln!(stderr, "mem: history: {PUSHED}");
        }
        Some(word) => {
            let _ = writeln!(stderr, "mem: history: push {word}");
            if let Some(note) = held_note(root, word) {
                let _ = writeln!(stderr, "mem: history: {note}");
            }
        }
        None => {}
    }
    log_report(root, env, report, push);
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

fn commit_with(
    root: &Path,
    env: &Env,
    runner: &Process,
    message: &dyn Fn(usize) -> String,
) -> Report {
    let state = config::state_dir(env);
    commit_if_changed(
        runner,
        &Request {
            store: root,
            message,
            validate: &|| problems(root),
            lock_wait: LOCK_WAIT,
            now: unix_now(),
            state: state.as_deref(),
        },
    )
}

/// `_commit_points`' `_push_after`: the sync runs after the commit, but not after a merge or rebase it found in
/// progress (one line only).
fn sync_after(sync: Option<Sync>, report: &Report) -> Option<&'static str> {
    if report.error.as_deref() == Some(IN_PROGRESS_TEXT) {
        return None;
    }
    sync?.finish()
}

/// The sync's read side, before the commit and before any other effect: `None` for a call that syncs nothing, the
/// hand-over when Python must answer. The hook form leaves the store to a running curation, which syncs nothing.
fn start_sync<'a>(
    root: &Path,
    env: &Env,
    runner: &'a Process,
    asked: &Asked,
    budget_start: Instant,
) -> Result<Option<Sync<'a>>, Deferral> {
    if asked.hook.is_some_and(|_| hook::curation_holds(env, root)) {
        return Ok(None);
    }
    match sync::start(root, env, runner, budget_start) {
        Start::Skip => Ok(None),
        Start::Handover(why) => cli::unported(why),
        Start::Ready(sync) => Ok(Some(sync)),
    }
}

/// The session hook's run: silent, exit 0, a record in the hook log and the reason of a failure kept.
fn run_hook(
    root: &Path,
    env: &Env,
    runner: &Process,
    asked: &Asked,
    hook: Hook,
    started: Instant,
    sync: Option<Sync>,
) -> i32 {
    hook::log_started(env, hook);
    if hook::yields_to_curation(env, root, hook, started) {
        return 0;
    }
    let stamp = local_stamp();
    let message = |files: usize| {
        if asked.text.is_empty() {
            session_message(hook.point, &stamp, files)
        } else {
            asked.text.to_owned()
        }
    };
    let report = commit_with(root, env, runner, &message);
    let push = sync_after(sync, &report);
    log_report(root, env, &report, push);
    hook::record_result(root, &report);
    hook::log_done(env, hook, started, &report);
    0
}

/// Runs `mem history commit` and returns its exit code; `None` when the call is not one this binary handles by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    // `cmd_history`'s `time.monotonic()`: before the store is resolved and judged, as the hook log's `ms` counts it
    let started = Instant::now();
    let (root_arg, rest) = cli::split_args(args, &["history"]).or_not_mine()?;
    // `merge-file` is `history_merge_file`'s call, not a commit line this parser failed to read
    if rest.first().is_some_and(|word| word == "merge-file") {
        return cli::not_mine();
    }
    let asked = parse(rest).or_unparsed(&["history"], rest)?;
    let env = Env::from_process();
    let Some(root): Option<PathBuf> = cli::resolve_store(root_arg, &env)? else {
        // no store: the session hook is silent, the command says so
        return cli::no_store_exit(&env, asked.hook.is_some());
    };
    // `_commit_points` reads the sync's clock before `invalid_changed` judges the store: the budget counts the check
    let budget_start = Instant::now();
    let runner =
        decide(&root, &env).or_unported("a store whose git state this port does not handle")?;
    let sync = start_sync(&root, &env, &runner, &asked, budget_start)?;
    if let Some(hook) = asked.hook {
        return Ok(run_hook(&root, &env, &runner, &asked, hook, started, sync));
    }
    let stamp = local_stamp();
    let message = |files: usize| {
        if asked.text.is_empty() {
            manual_message(&stamp, files)
        } else {
            asked.text.to_owned()
        }
    };
    let report = commit_with(&root, &env, &runner, &message);
    let push = sync_after(sync, &report);
    let (stdout, stderr, code) = finish(&root, &env, &report, push);
    Ok(cli::finish(stdout.as_bytes(), stderr.as_bytes(), code))
}

#[cfg(test)]
mod tests;
