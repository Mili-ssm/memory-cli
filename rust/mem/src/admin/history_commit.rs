//! Mirrors `memory_cli/commands/admin.py` (`cmd_history`, `_history_commit`, `common._commit_points`).
//!
//! `mem [--root ROOT] history commit [-m TEXT] [--hook [--detached] [--point start|end]]`, native for a store that
//! is a git repository whose commit this port can finish as Python does (`hook.rs`: the session hook's form).
//! A store that is not a folder or not a repository is refused in Python's words (the hook form is silent, exit 0);
//! a store without `mem-store.yaml`, one whose `.git` is a file and a commit lock that is a link are committed as
//! Python does (the lock fails in its words). Everything else goes to `mem-py` unchanged, before any side effect:
//! `-n`, `=` forms and abbreviations, `--point` or `--detached` without `--hook`, a stopped-merge marker with no state
//! folder to take the write lock in, a store `mem check` cannot judge, a name in the tree that is not text, no git on
//! `PATH`.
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
use mem_core::files;
use mem_core::memories::Deferral;
use mem_core::notes::check;
use mem_core::py;
use mem_core::store_history::commit::{
    FAILED_NAME, HELD_NAME, IN_PROGRESS_TEXT, LOCK_NAME, Report, Request, commit_if_changed,
    local_stamp, manual_message, oversized, session_message,
};
use mem_core::store_history::git_run::{self, Process};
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

/// What the words after `history` ask: the commit, or the listing of the last `count` commits.
#[derive(Debug, PartialEq, Eq)]
enum Call<'a> {
    Commit(Asked<'a>),
    Log(i64),
}

/// The commits `mem history` lists without `-n`.
const LISTED: i64 = 10;

/// `-n N` of the listing: `int()` of a sign and ASCII digits that fit 64 bits (any other form is Python's).
fn listing_count(word: &str) -> Option<i64> {
    let digits = word.strip_prefix(['+', '-']).unwrap_or(word);
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| word.parse().ok())?
}

/// `-m` of the commit: the next word, which must not look like an option, or the text glued to it (`-mTEXT`,
/// `-m=TEXT`: both versions of argparse read the rest of the word as the value).
fn message<'a>(word: &'a str, rest: &mut std::slice::Iter<'a, OsString>) -> Option<&'a str> {
    match word.strip_prefix("-m") {
        Some("") => rest.next()?.to_str().filter(|text| !text.starts_with('-')),
        Some(glued) => {
            Some(glued.strip_prefix('=').unwrap_or(glued)).filter(|text| !text.is_empty())
        }
        None => None,
    }
}

/// `None` for any other shape: a listing flag after `commit`, a repeated or abbreviated option, `--long=value`
/// forms, a point that is not `start` or `end`, a text that looks like an option, stray words.
fn parse(rest: &[OsString]) -> Option<Call<'_>> {
    let (count, words) = match rest {
        [flag, number, tail @ ..] if flag == "-n" => (Some(listing_count(number.to_str()?)?), tail),
        _ => (None, rest),
    };
    match words.split_first() {
        None => Some(Call::Log(count.unwrap_or(LISTED))),
        Some((commit, options)) if commit == "commit" => parse_commit(options).map(Call::Commit),
        Some(_) => None,
    }
}

/// The options of `commit`; `--point` and `--detached` are read and ignored without `--hook`, as argparse does.
fn parse_commit(options: &[OsString]) -> Option<Asked<'_>> {
    let (mut text, mut hook, mut point, mut detached) = (None, false, None, false);
    let mut words = options.iter();
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        match word {
            _ if word.starts_with("-m") && text.is_none() => {
                text = Some(message(word, &mut words)?);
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

/// The git runner, once the call is one this port answers; the hand-over, with its reason, when Python must answer.
fn decide(root: &Path, env: &Env) -> Result<Process, Deferral> {
    // a stopped merge is finished or rolled back under the memory write lock, which needs its folder
    if !absent(&root.join(".git").join(MERGING_NAME)) && config::state_dir(env).is_none() {
        return cli::unported("a stopped merge with no state folder to lock in");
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
        return cli::unported("a store path Python prints in another form");
    }
    let runner = Process::new(root.to_path_buf()).or_unported("a commit without git on PATH")?;
    oversized(root).or_unported("a name in the tree that is not text")?;
    // only whether the store can be judged natively; the result is not used
    check(root)
        .ok()
        .or_unported("a store `mem check` cannot judge")?;
    Ok(runner)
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

/// `_history_repo`: the store as a repository, or `Err` with the call's answer: Python's words, or for the session
/// hook (`silent`) exit 0 without a word.
fn repository(root_arg: Option<&str>, env: &Env, silent: bool) -> Result<PathBuf, Handled> {
    let Some(root) = cli::resolve_store(root_arg, env).map_err(Err)? else {
        return Err(cli::no_store_exit(env, silent));
    };
    let git_dir = root.join(".git");
    if files::stat_raises(&root) || files::stat_raises(&git_dir) {
        return Err(cli::unported("a store path Python cannot stat"));
    }
    let refused = if !root.is_dir() {
        Some("the store folder does not exist: {}")
    } else if !git_dir.exists() {
        Some("{} is not a git repository (run \"mem history init\")")
    } else {
        None
    };
    let Some(words) = refused else {
        return Ok(root);
    };
    if silent {
        return Err(Ok(0));
    }
    // only a refusal prints the store, as pathlib does
    let Some(shown) = files::path_text(&root) else {
        return Err(cli::unported("a store path Python cannot print"));
    };
    Err(Ok(cli::refuse(&words.replace("{}", &shown))))
}

/// `_history_log`: the last `count` commits, one line each. Reads only; a log Python cannot print goes to Python.
fn list(root_arg: Option<&str>, count: i64) -> Handled {
    let env = Env::from_process();
    let root = match repository(root_arg, &env, false) {
        Ok(root) => root,
        Err(answer) => return answer,
    };
    let runner = Process::new(root).or_unported("a history listing without git on PATH")?;
    let number = format!("-n{}", count.max(1));
    let args = ["log", number.as_str(), "--date=short", "--format=%h %ad %s"];
    match git_run::checked(&runner, &args) {
        Ok(done) => {
            let Ok(text) = String::from_utf8(done.stdout) else {
                return cli::unported("a commit log that is not UTF-8");
            };
            let lines = py::splitlines(&text).join("\n");
            Ok(cli::finish(format!("{lines}\n").as_bytes(), b"", 0))
        }
        Err(error) => Ok(cli::finish(
            b"",
            format!("mem: history: {}\n", error.0).as_bytes(),
            1,
        )),
    }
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
    let asked = match parse(rest).or_unparsed(&["history"], rest)? {
        Call::Commit(asked) => asked,
        Call::Log(count) => return list(root_arg, count),
    };
    let env = Env::from_process();
    let root = match repository(root_arg, &env, asked.hook.is_some()) {
        Ok(root) => root,
        Err(answer) => return answer,
    };
    // `_commit_points` reads the sync's clock before `invalid_changed` judges the store: the budget counts the check
    let budget_start = Instant::now();
    let runner = decide(&root, &env)?;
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
