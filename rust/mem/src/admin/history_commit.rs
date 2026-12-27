//! Mirrors `memory_cli/commands/admin.py` (`cmd_history`, `_history_commit`, `common._commit_points`).
//!
//! `mem [--root ROOT] history init [STORE]` is in [`init`].
//! `mem [--root ROOT] history commit [-m TEXT] [--hook] [--detached] [--point start|end]`, native for a store that
//! is a git repository whose commit this port can finish as Python does (`hook.rs`: the session hook's form).
//! A store that is not a folder or not a repository is refused in Python's words (the hook form is silent, exit 0);
//! a store without `mem-store.yaml`, one whose `.git` is a file and a commit lock that is a link are committed as
//! Python does (the lock fails in its words). Everything else goes to `mem-py` unchanged, before any side effect:
//! another shape of the words, a stopped-merge marker with no state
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
mod init;

use self::hook::Hook;
use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::Env;
use mem_core::files;
use mem_core::notes::check;
use mem_core::py;
use mem_core::store_history::commit::{Report, local_stamp, manual_message, session_message};
use mem_core::store_history::git_run::{self, Process};
use mem_core::store_history::point;
use mem_core::store_history::sync::{PUSHED, Sync};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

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
    /// `init [STORE]`.
    Init(Option<&'a str>),
    Log(i64),
}

/// The commits `mem history` lists without `-n`.
const LISTED: i64 = 10;

/// `-n N` of the listing: what `int()` reads, a number beyond 64 bits as the largest or smallest.
fn listing_count(word: &str) -> Option<i64> {
    let number = py::int::int(word)?;
    i64::try_from(number.clamp(i64::MIN.into(), i64::MAX.into())).ok()
}

/// The `-n` options in front of the words (`-n 5`, `-n5`, `-n=5`; the last one wins) and the words after them;
/// `None` for a count `int()` refuses.
fn count_and_words(mut rest: &[OsString]) -> Option<(Option<i64>, &[OsString])> {
    let mut count = None;
    while let Some((flag, tail)) = rest.split_first() {
        let Some(glued) = flag.to_str().and_then(|word| word.strip_prefix("-n")) else {
            break;
        };
        let (number, tail) = if glued.is_empty() {
            let (number, tail) = tail.split_first()?;
            (number.to_str()?, tail)
        } else {
            (glued.strip_prefix('=').unwrap_or(glued), tail)
        };
        count = Some(listing_count(number)?);
        rest = tail;
    }
    Some((count, rest))
}

/// `-m` of the commit: the next word, which must not look like an option, or the text glued to it (`-mTEXT`,
/// `-m=TEXT`: both versions of argparse read the rest of the word as the value).
fn message<'a>(word: &'a str, rest: &mut std::slice::Iter<'a, OsString>) -> Option<&'a str> {
    match word.strip_prefix("-m") {
        Some("") => rest.next()?.to_str(),
        Some(glued) => {
            Some(glued.strip_prefix('=').unwrap_or(glued)).filter(|text| !text.is_empty())
        }
        None => None,
    }
}

/// `None` for any other shape: a listing flag after `commit`, an abbreviated option or `--long=value` form (`main`
/// writes those in full first), a point that is not `start` or `end`, a text that looks like an option, stray words.
fn parse(rest: &[OsString]) -> Option<Call<'_>> {
    let (count, words) = count_and_words(rest)?;
    match words.split_first() {
        Some((init, folder)) if init == "init" && count.is_none() => parse_init(folder),
        None => Some(Call::Log(count.unwrap_or(LISTED))),
        Some((commit, options)) if commit == "commit" => parse_commit(options).map(Call::Commit),
        Some(_) => None,
    }
}

/// The words after `init`: none, or one folder that is not an option.
fn parse_init(words: &[OsString]) -> Option<Call<'_>> {
    match words {
        [] => Some(Call::Init(None)),
        [folder] => {
            let folder = folder.to_str()?;
            // an empty word is no folder for Python: the store is resolved
            (!cli::is_option(folder))
                .then_some(Call::Init(Some(folder).filter(|folder| !folder.is_empty())))
        }
        _ => None,
    }
}

/// The options of `commit`; `--point` and `--detached` are read and ignored without `--hook`, as argparse does.
fn parse_commit(options: &[OsString]) -> Option<Asked<'_>> {
    let (mut text, mut hook, mut point, mut detached) = (None, false, None, false);
    let mut words = options.iter();
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        match word {
            _ if word.starts_with("-m") => {
                text = Some(message(word, &mut words)?);
            }
            "--hook" => hook = true,
            "--detached" => detached = true,
            "--point" => {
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

/// The answer of a commit that cannot be made, decided before any effect: the reason on stderr and exit 2, or for
/// the session hook exit 0 without a word and the reason kept in the hook log.
fn no_commit(root: &Path, env: &Env, asked: &Asked, started: Instant, why: &str) -> i32 {
    let Some(hook) = asked.hook else {
        return cli::refuse(&format!("history: {why}; nothing was committed."));
    };
    let report = Report {
        commit: None,
        held: Vec::new(),
        warnings: Vec::new(),
        error: Some(why.to_owned()),
    };
    hook::log_started(env, hook);
    hook::record_result(root, &report);
    hook::log_done(env, hook, started, &report);
    0
}

/// `invalid_changed`'s `check(store)`: the paths with a problem now; `None` when the store cannot be judged.
fn problems(root: &Path) -> Option<Vec<String>> {
    let found = check(root).ok()?;
    Some(found.into_iter().map(|problem| problem.path).collect())
}

/// What the call prints and its exit code once the commit ran, after the usage lines of the warnings and the failure.
fn finish(root: &Path, env: &Env, report: &Report, push: Option<&str>) -> (String, String, i32) {
    let mut stderr = point::settle(root, env, report, push);
    if push == Some(PUSHED) {
        let _ = writeln!(stderr, "mem: history: {PUSHED}");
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
    point::commit_with(root, env, runner, &problems, unix_now(), message)
}

/// The sync's read side, before the commit and before any other effect: `None` for a call that syncs nothing. The
/// hook form leaves the store to a running curation, which syncs nothing.
fn start_sync<'a>(
    root: &Path,
    env: &Env,
    runner: &'a Process,
    asked: &Asked,
    budget_start: Instant,
) -> Result<Option<Sync<'a>>, &'static str> {
    if asked.hook.is_some_and(|_| hook::curation_holds(env, root)) {
        return Ok(None);
    }
    point::start_sync(root, env, runner, budget_start)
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
    let push = point::sync_after(sync, &report);
    point::log_report(root, env, &report, push);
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
        return Err(Ok(if silent {
            0
        } else {
            cli::refuse_unstated(&root)
        }));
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
    Err(Ok(cli::refuse(&words.replace("{}", &cli::shown(&root)))))
}

/// `_history_log`: the last `count` commits, one line each. Reads only.
fn list(root_arg: Option<&str>, count: i64) -> Handled {
    let env = Env::from_process();
    let root = match repository(root_arg, &env, false) {
        Ok(root) => root,
        Err(answer) => return answer,
    };
    let Some(runner) = Process::new(root) else {
        return Ok(cli::refuse("history: git is not on the PATH."));
    };
    let number = format!("-n{}", count.max(1));
    let args = ["log", number.as_str(), "--date=short", "--format=%h %ad %s"];
    match git_run::checked(&runner, &args) {
        Ok(done) => {
            let text = String::from_utf8_lossy(&done.stdout);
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
        Call::Init(folder) => return init::run(folder, root_arg),
    };
    let env = Env::from_process();
    let root = match repository(root_arg, &env, asked.hook.is_some()) {
        Ok(root) => root,
        Err(answer) => return answer,
    };
    // `_commit_points` reads the sync's clock before `invalid_changed` judges the store: the budget counts the check
    let budget_start = Instant::now();
    let runner = match point::decide(&root, &env, &problems) {
        Ok(runner) => runner,
        Err(why) => return Ok(no_commit(&root, &env, &asked, started, why)),
    };
    let sync = match start_sync(&root, &env, &runner, &asked, budget_start) {
        Ok(sync) => sync,
        Err(why) => return Ok(no_commit(&root, &env, &asked, started, why)),
    };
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
    let push = point::sync_after(sync, &report);
    let (stdout, stderr, code) = finish(&root, &env, &report, push);
    Ok(cli::finish(stdout.as_bytes(), stderr.as_bytes(), code))
}

#[cfg(test)]
mod tests;
