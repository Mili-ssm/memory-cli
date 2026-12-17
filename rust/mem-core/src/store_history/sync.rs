//! Mirrors `memory_cli/core/store_history/sync.py` (`push_listed`, `_plan`, `_run_fetch`, `_run_push`, `_push_step`,
//! `_under_push_lock`, `_sync_checked`, `sync`, and the merge: `ensure_merge_driver`, `_compute`, `_merge_commit`,
//! `_apply_locked`, `_integrate`) for a store listed in the `push` file.
//!
//! Python syncs after the commit; this port reads first and writes after, so a hand-over leaves no trace:
//!
//! 1. [`start`], before the commit: reads the integration state and the upstream, looks at the push lock without
//!    taking it, runs the fetch (it only moves remote-tracking refs, and Python fetches again after a hand-over)
//!    and counts what the upstream has that the store lacks. Anything this port cannot answer as Python does is a
//!    [`Start::Handover`].
//! 2. [`Sync::finish`], after the commit: the pending marker, the push lock, the merge driver, the merge of an
//!    upstream that is ahead (under the commit lock, with the marker that lets the next commit recover it), the
//!    push, the outcome word.
//!
//! The merge driver names this `mem` binary (`std::env::current_exe`), where Python's names its interpreter: each
//! sync rewrites the line, so Python and Rust syncs alternate and both drivers merge alike.
//!
//! Known differences, accepted (Task 12z): the fetch runs before the push lock is taken (Python fetches under it), so a
//! sync racing another session's may word a ref-lock failure where Python would find the lock busy and stay silent;
//! Python's `_group_dies_with_us` (the push's process group killed on SIGTERM, SIGINT or SIGHUP) is not ported, so an
//! interrupted `mem` leaves its git child to finish or time out on its own.
//!
//! Decisions are pure ([`failure_word`], [`usable`], [`clamp`], [`driver_line`]); git and the files sit at the edges
//! behind [`Git`].

use super::commit::{self, integration_marker};
use super::git_run::{Fault, Output, Process, Runner};
use super::merge_apply::{Ctx, Merge, Stop};
use crate::config::{self, Env};
use crate::files;
use crate::platform::{locks, safe_io};
use crate::py;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// `SYNC_BUDGET`: a whole sync, counted from the start of the commit point.
pub const BUDGET: Duration = Duration::from_secs(25);
/// `git_run.MIN_STEP`: a step is not started with less time left than this.
pub const MIN_STEP: Duration = Duration::from_secs(2);
const FETCH_TIMEOUT: Duration = Duration::from_secs(8);
const PUSH_TIMEOUT: Duration = Duration::from_secs(15);
const MERGE_TIMEOUT: Duration = Duration::from_secs(15);
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// `commit.LOCK_WAIT`.
const COMMIT_LOCK_WAIT: Duration = Duration::from_secs(10);
pub const PUSH_FILE: &str = "push";
pub const PUSH_LOCK_NAME: &str = "mem-push.lock";
pub const PENDING_NAME: &str = "mem-push-pending";
pub const DIVERGED_NAME: &str = "mem-diverged";
pub const PUSHED: &str = "pushed";
const DRIVER: &str = "mem-memory";
const DRIVER_NAME: &str = "mem memory file merge";
const ATTRIBUTES: [&str; 2] = [
    "memories/*.md merge=mem-memory",
    "projects/*/*.md merge=mem-memory",
];
/// `_FAILURE_PHRASES`, in the order Python tries them.
const FAILURE_PHRASES: [(&str, &[&str]); 3] = [
    (
        "rejected",
        &["[rejected]", "non-fast-forward", "fetch first"],
    ),
    (
        "auth",
        &[
            "authentication failed",
            "permission denied",
            "could not read username",
            "could not read password",
            "terminal prompts disabled",
            "host key verification failed",
            "error: 403",
            "returned error: 40",
        ],
    ),
    (
        "network",
        &[
            "could not resolve host",
            "connection refused",
            "connection timed out",
            "connection reset",
            "connection closed",
            "network is unreachable",
            "no route to host",
            "unable to access",
            "could not read from remote repository",
        ],
    ),
];

/// `push_listed`: a line of the `push` config file, stripped, equals the store's resolved path. Never in a sandbox.
#[must_use]
pub fn push_listed(store: &Path, env: &Env) -> bool {
    if env.get_exact("MEM_SANDBOX") == Some("1") {
        return false;
    }
    let Some(text) = config::config_dir(env)
        .and_then(|dir| fs::read(dir.join(PUSH_FILE)).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return false;
    };
    let here = files::resolve(store);
    py::splitlines(&text)
        .into_iter()
        .any(|line| Path::new(py::strip(line)).as_os_str() == here.as_os_str())
}

/// `_failure_word`: the one word for git's stderr, never its text (it can hold a URL or a credential).
#[must_use]
pub fn failure_word(stderr: &str) -> &'static str {
    let text = stderr.to_lowercase();
    FAILURE_PHRASES
        .iter()
        .find(|(_, phrases)| phrases.iter().any(|phrase| text.contains(phrase)))
        .map_or("other", |(word, _)| word)
}

/// `_plan`'s last test: a remote that is not this repository and a branch under `refs/heads/`.
#[must_use]
pub fn usable(remote: &str, reference: &str) -> bool {
    !remote.is_empty() && remote != "." && reference.starts_with("refs/heads/")
}

/// `git_run._step_timeout`: the smaller of `own` and the time left; `None` when under [`MIN_STEP`] is left.
#[must_use]
pub fn clamp(own: Duration, left: Duration) -> Option<Duration> {
    (left >= MIN_STEP).then(|| own.min(left))
}

/// The git a sync runs: ordinary calls, and the network calls that never prompt and run in their own group.
pub trait Git {
    /// An ordinary call (`git_run._run`) with its timeout.
    ///
    /// # Errors
    /// A [`Fault`] when git could not start or ran past `timeout`.
    fn call(&self, args: &[String], timeout: Duration) -> Result<Output, Fault>;

    /// `_run_grouped`: `None` when the call timed out.
    fn grouped(&self, args: &[String], timeout: Duration) -> Option<Output>;
}

impl Git for Process {
    fn call(&self, args: &[String], timeout: Duration) -> Result<Output, Fault> {
        self.with_timeout(timeout).run(args)
    }

    fn grouped(&self, args: &[String], timeout: Duration) -> Option<Output> {
        self.run_grouped(args, timeout)
    }
}

/// The time a sync has left (`git_run._DEADLINE`).
struct Budget(Instant);

impl Budget {
    fn clamp(&self, own: Duration) -> Option<Duration> {
        clamp(own, self.0.saturating_duration_since(Instant::now()))
    }
}

/// Every ordinary call of the sync, timed as `git_run._run` times it inside a sync.
struct Limited<'a> {
    git: &'a dyn Git,
    budget: &'a Budget,
}

impl Runner for Limited<'_> {
    fn run(&self, args: &[String]) -> Result<Output, Fault> {
        match self.budget.clamp(CALL_TIMEOUT) {
            Some(timeout) => self.git.call(args, timeout),
            None => Err(Fault::Timeout("the sync time budget is spent".to_owned())),
        }
    }
}

/// The calls of a merge being applied: no budget, as Python resets its deadline there (a started apply is finished,
/// and stopping inside it is what the marker recovers).
struct Fixed<'a>(&'a dyn Git);

impl Runner for Fixed<'_> {
    fn run(&self, args: &[String]) -> Result<Output, Fault> {
        self.0.call(args, CALL_TIMEOUT)
    }
}

/// A git call that did not give text: `GitTimeoutError` or any other `GitError`.
#[derive(Clone, Copy)]
enum Failed {
    Timeout,
    Error,
}

/// How `sync` words an exception: `timeout` for a killed call, `other` for anything else.
fn word(failed: Failed) -> &'static str {
    match failed {
        Failed::Timeout => "timeout",
        Failed::Error => "other",
    }
}

fn stop_word(stop: &Stop) -> &'static str {
    match stop {
        Stop::Timeout(_) => "timeout",
        Stop::Git(_) | Stop::Io(_) => "other",
    }
}

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

/// `git_run._git`, told apart by what `_plan` and `sync` tell apart.
fn text(runner: &dyn Runner, args: &[&str]) -> Result<String, Failed> {
    match runner.run(&owned(args)) {
        Err(Fault::Timeout(_)) => Err(Failed::Timeout),
        Err(Fault::Spawn(_)) => Err(Failed::Error),
        Ok(done) if done.code != 0 => Err(Failed::Error),
        Ok(done) => Ok(String::from_utf8_lossy(&done.stdout).into_owned()),
    }
}

/// The upstream of the branch and how far the branch is ahead of it.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub remote: String,
    pub reference: String,
    pub ahead: u64,
}

/// `_plan`: `Ok(None)` without a usable upstream, `Err` when a call timed out.
fn read_plan(runner: &dyn Runner) -> Result<Option<Plan>, Failed> {
    let ask = |args: &[&str]| match text(runner, args) {
        Ok(out) => Ok(Some(py::strip(&out).to_owned())),
        Err(Failed::Error) => Ok(None),
        Err(Failed::Timeout) => Err(Failed::Timeout),
    };
    let Some(branch) = ask(&["symbolic-ref", "-q", "--short", "HEAD"])? else {
        return Ok(None);
    };
    let Some(remote) = ask(&["config", "--get", &format!("branch.{branch}.remote")])? else {
        return Ok(None);
    };
    let Some(reference) = ask(&["config", "--get", &format!("branch.{branch}.merge")])? else {
        return Ok(None);
    };
    let Some(count) = ask(&["rev-list", "--count", "@{u}..HEAD"])? else {
        return Ok(None);
    };
    let Ok(ahead) = count.parse::<u64>() else {
        return Ok(None);
    };
    Ok(usable(&remote, &reference).then_some(Plan {
        remote,
        reference,
        ahead,
    }))
}

/// `merge_driver_line`: the string git runs through a shell; the program is quoted, and its `%` is written `%%`
/// because git expands `%O`, `%A`, `%B` in the string first.
#[must_use]
pub fn driver_line(program: &str) -> String {
    let command = [program, "history", "merge-file"]
        .map(py::shlex_quote)
        .join(" ");
    format!("{} %O %A %B %P", command.replace('%', "%%"))
}

/// The driver line naming the running binary; `None` when its path is not text.
fn running_driver() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(driver_line(exe.to_str()?))
}

fn attributes_path(git_dir: &Path) -> PathBuf {
    git_dir.join("info").join("attributes")
}

/// `ensure_merge_driver`: register `mem history merge-file` as the git merge driver of the store's global and
/// linked projects' memories. Both places are local to a clone, so every sync rewrites them.
fn register_driver(runner: &dyn Runner, git_dir: &Path, driver: &str) -> Result<(), &'static str> {
    let name = format!("merge.{DRIVER}.name");
    let key = format!("merge.{DRIVER}.driver");
    text(runner, &["config", &name, DRIVER_NAME]).map_err(word)?;
    text(runner, &["config", &key, driver]).map_err(word)?;
    let path = attributes_path(git_dir);
    let have = match fs::read(&path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| "other")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return Err("other"),
    };
    let mut lines = py::splitlines(&have);
    let missing: Vec<&str> = ATTRIBUTES
        .into_iter()
        .filter(|line| !lines.contains(line))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    lines.extend(missing);
    let data = format!("{}\n", lines.join("\n"));
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(|_| "other")?;
    }
    safe_io::replace_file(&path, data.as_bytes(), None).map_err(|_| "other")
}

/// What `covers_projects` finds in a store's clone.
#[derive(Debug, PartialEq, Eq)]
pub enum Routing {
    /// No `.git` entry: `is_repo` is false, nothing to route.
    NotARepo,
    /// The attributes file routes `projects/*/*.md` to the merge driver.
    Covered,
    /// A clone whose attributes lack it (or cannot be read as a file).
    Missing,
    /// An attributes file that is not UTF-8: Python's `read_text` raises, its answer is its own.
    Unreadable,
}

/// `history_sync.covers_projects` behind `is_repo`.
#[must_use]
pub fn projects_routing(store: &Path) -> Routing {
    let git_dir = store.join(".git");
    if !git_dir.exists() {
        return Routing::NotARepo;
    }
    match fs::read(attributes_path(&git_dir)) {
        Err(_) => Routing::Missing,
        Ok(bytes) => match String::from_utf8(bytes) {
            Err(_) => Routing::Unreadable,
            Ok(have) if py::splitlines(&have).contains(&ATTRIBUTES[1]) => Routing::Covered,
            Ok(_) => Routing::Missing,
        },
    }
}

/// Whether [`route_projects`] has what it needs (git on `PATH`, a binary path that is text).
#[must_use]
pub fn can_route(store: &Path) -> bool {
    Process::new(store.to_path_buf()).is_some() && running_driver().is_some()
}

/// `_merge_driver_ready` after the check: try to register the driver (a failure of git or of the file is
/// suppressed, as Python does) and say whether the clone now routes `projects/*/*.md` to it. `None` without git
/// or a binary path that is not text: nothing was tried.
#[must_use]
pub fn route_projects(store: &Path) -> Option<bool> {
    let runner = Process::new(store.to_path_buf())?;
    let driver = running_driver()?;
    let _ = register_driver(&runner, &store.join(".git"), &driver);
    Some(projects_routing(store) == Routing::Covered)
}

/// What [`start`] found.
pub enum Start<'a> {
    /// No sync: not a listed store.
    Skip,
    /// Python must answer; the reason names why. Nothing was written.
    Handover(&'static str),
    Ready(Sync<'a>),
}

enum State {
    /// No usable upstream: `no-upstream`.
    NoUpstream,
    /// Another push or sync holds the push lock: nothing to do but the pending marker.
    Busy,
    /// `fetched` is the failure word of the fetch, `None` after a good one; `driver` the line to register.
    Open {
        fetched: Option<&'static str>,
        driver: String,
    },
}

/// A sync ready to finish after the commit.
pub struct Sync<'a> {
    git: &'a dyn Git,
    git_dir: PathBuf,
    budget: Budget,
    state: State,
    /// The folder of the memory write lock, for the writes of a merge.
    write_lock_dir: Option<PathBuf>,
}

/// The read side of the sync, before the commit. `now` is the start of the commit point (the budget's origin).
#[must_use]
pub fn start<'a>(store: &Path, env: &Env, git: &'a dyn Git, now: Instant) -> Start<'a> {
    if !push_listed(store, env) {
        return Start::Skip;
    }
    let git_dir = store.join(".git");
    let budget = Budget(now + BUDGET);
    let write_lock_dir = config::state_dir(env);
    let state = match early(&git_dir, git, &budget, write_lock_dir.is_some()) {
        Ok(state) => state,
        Err(reason) => return Start::Handover(reason),
    };
    Start::Ready(Sync {
        git,
        git_dir,
        budget,
        state,
        write_lock_dir,
    })
}

fn early(
    git_dir: &Path,
    git: &dyn Git,
    budget: &Budget,
    can_merge: bool,
) -> Result<State, &'static str> {
    let runner = Limited { git, budget };
    let timed_out = |failed: Failed| match failed {
        Failed::Timeout => "a git call timed out",
        Failed::Error => "a git call failed",
    };
    if integration_marker(git_dir)
        || !py::strip(&text(&runner, &["ls-files", "-u"]).map_err(timed_out)?).is_empty()
    {
        return Err("a merge or rebase is in progress");
    }
    let Some(plan) = read_plan(&runner).map_err(timed_out)? else {
        return Ok(State::NoUpstream);
    };
    let lock = git_dir.join(PUSH_LOCK_NAME);
    // `open_lock` refuses a link: Python's answer to one is its own
    if fs::symlink_metadata(&lock).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err("a push lock that is a link");
    }
    if locks::is_held(&lock) {
        return Ok(State::Busy);
    }
    // `ensure_merge_driver` reads the attributes as text: Python's answer to a file that is not is its own
    if fs::read(attributes_path(git_dir)).is_ok_and(|bytes| String::from_utf8(bytes).is_err()) {
        return Err("an attributes file that is not UTF-8");
    }
    let driver = running_driver().ok_or("the running mem binary has no text path")?;
    let fetched = fetch(git, budget, &plan);
    if fetched.is_none() {
        let behind = text(&runner, &["rev-list", "--count", "HEAD..@{u}"])
            .ok()
            .and_then(|count| py::strip(&count).parse::<u64>().ok())
            .ok_or("the upstream could not be compared")?;
        if behind > 0 && !can_merge {
            return Err("a merge needs the memory write lock and there is no state folder");
        }
    }
    Ok(State::Open { fetched, driver })
}

/// `_run_fetch`: `None` after a good fetch, else a failure word.
fn fetch(git: &dyn Git, budget: &Budget, plan: &Plan) -> Option<&'static str> {
    let Some(timeout) = budget.clamp(FETCH_TIMEOUT) else {
        return Some("timeout");
    };
    let args = owned(&[
        "fetch",
        "--no-tags",
        "--recurse-submodules=no",
        "--",
        &plan.remote,
        &plan.reference,
    ]);
    match git.grouped(&args, timeout) {
        None => Some("timeout"),
        Some(done) if done.code == 0 => None,
        Some(done) => Some(failure_word(&String::from_utf8_lossy(&done.stderr))),
    }
}

/// `_run_push`: `PUSHED` or a failure word. Never forced.
fn push(git: &dyn Git, budget: &Budget, plan: &Plan) -> &'static str {
    let Some(timeout) = budget.clamp(PUSH_TIMEOUT) else {
        return "timeout";
    };
    let args = owned(&[
        "push",
        "--no-follow-tags",
        "--recurse-submodules=no",
        "--",
        &plan.remote,
        &format!("HEAD:{}", plan.reference),
    ]);
    match git.grouped(&args, timeout) {
        None => "timeout",
        Some(done) if done.code == 0 => PUSHED,
        Some(done) => failure_word(&String::from_utf8_lossy(&done.stderr)),
    }
}

impl Sync<'_> {
    fn marker(&self, name: &str) -> PathBuf {
        self.git_dir.join(name)
    }

    /// `_mark_pending`: an older marker keeps its time, so a push that keeps failing ages it.
    fn mark_pending(&self) {
        let path = self.marker(PENDING_NAME);
        if !path.exists() {
            let _ = fs::File::create(path);
        }
    }

    fn clear_pending(&self) {
        let _ = fs::remove_file(self.marker(PENDING_NAME));
    }

    /// `sync`: the outcome word after the commit (`pushed`, a failure word), `None` when nothing was done or the
    /// store is in step. Every word but `pushed` leaves the pending marker. Never fails.
    #[must_use]
    pub fn finish(self) -> Option<&'static str> {
        let outcome = if self.budget.clamp(MIN_STEP).is_none() {
            Some("timeout")
        } else {
            self.after_commit()
        };
        if outcome.is_some_and(|word| word != PUSHED) {
            self.mark_pending();
        }
        outcome
    }

    /// `_sync_checked` and what follows it, from the plan the commit left.
    fn after_commit(&self) -> Option<&'static str> {
        let State::Open { fetched, driver } = &self.state else {
            return self.without_lock();
        };
        let runner = Limited {
            git: self.git,
            budget: &self.budget,
        };
        let plan = match read_plan(&runner) {
            Err(Failed::Timeout) => return Some("timeout"),
            Err(Failed::Error) | Ok(None) => return Some("no-upstream"),
            Ok(Some(plan)) => plan,
        };
        if plan.ahead > 0 {
            self.mark_pending(); // commits wait for a sync that works, also when another one runs now
        }
        let Ok(lock) = locks::open_lock(&self.marker(PUSH_LOCK_NAME), 0o644) else {
            return Some("other");
        };
        match locks::try_lock(&lock, false) {
            Ok(()) => {}
            Err(error) => {
                locks::release(lock);
                return (error.kind() != std::io::ErrorKind::WouldBlock).then_some("other");
            }
        }
        let outcome = self.sync_locked(&runner, &plan, *fetched, driver);
        locks::release(lock);
        outcome
    }

    /// `_sync_locked`: the driver, the fetch's outcome, the merge, then the push.
    fn sync_locked(
        &self,
        runner: &dyn Runner,
        plan: &Plan,
        fetched: Option<&'static str>,
        driver: &str,
    ) -> Option<&'static str> {
        if let Err(word) = self.ensure_driver(runner, driver) {
            return Some(word);
        }
        let outcome = fetched.or_else(|| self.integrate(runner, plan).err());
        outcome.or_else(|| self.push_step(runner))
    }

    /// `ensure_merge_driver` on this sync's clone.
    fn ensure_driver(&self, runner: &dyn Runner, driver: &str) -> Result<(), &'static str> {
        register_driver(runner, &self.git_dir, driver)
    }

    fn count(runner: &dyn Runner, span: &str) -> Result<u64, &'static str> {
        let out = text(runner, &["rev-list", "--count", span]).map_err(word)?;
        py::strip(&out).parse().map_err(|_| "other")
    }

    fn rev(runner: &dyn Runner, rev: &str) -> Result<String, &'static str> {
        let out = text(runner, &["rev-parse", "--verify", rev]).map_err(word)?;
        Ok(py::strip(&out).to_owned())
    }

    fn clear_diverged(&self) -> Result<(), &'static str> {
        match fs::remove_file(self.marker(DIVERGED_NAME)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err("other"),
            _ => Ok(()),
        }
    }

    /// `_integrate`: merge a fetched upstream that holds commits HEAD lacks; `Ok` when applied or when there was
    /// nothing to take, else the failure word.
    fn integrate(&self, runner: &dyn Runner, plan: &Plan) -> Result<(), &'static str> {
        if Self::count(runner, "HEAD..@{u}")? == 0 {
            return self.clear_diverged(); // in step again, however it came about
        }
        let merge = self.compute(runner, plan)?;
        if self.budget.clamp(MIN_STEP).is_none() {
            return Err("timeout"); // no time left: apply nothing
        }
        self.apply_locked(&merge)
    }

    /// `_compute`: step 1 of a sync, with no lock and nothing touched: the commit to move HEAD to.
    fn compute(&self, runner: &dyn Runner, plan: &Plan) -> Result<Merge, &'static str> {
        let old = Self::rev(runner, "HEAD")?;
        if Self::count(runner, "@{u}..HEAD")? == 0 {
            return Ok(Merge {
                old,
                new: Self::rev(runner, "@{u}")?, // fast-forward
            });
        }
        let new = self.merge_commit(runner, plan)?;
        Ok(Merge { old, new })
    }

    /// `_merge_commit`: the merge of the upstream into HEAD, written off the working tree.
    fn merge_commit(&self, runner: &dyn Runner, plan: &Plan) -> Result<String, &'static str> {
        let Some(timeout) = self.budget.clamp(MERGE_TIMEOUT) else {
            return Err("timeout");
        };
        let args = owned(&[
            "merge-tree",
            "--write-tree",
            "-X",
            "no-renames",
            "HEAD",
            "@{u}",
        ]);
        let Some(done) = self.git.grouped(&args, timeout) else {
            return Err("timeout");
        };
        let out = String::from_utf8_lossy(&done.stdout).into_owned();
        if done.code == 1 {
            fs::File::create(self.marker(DIVERGED_NAME)).map_err(|_| "other")?;
            return Err("diverged");
        }
        if done.code != 0 || py::strip(&out).is_empty() {
            return Err("other");
        }
        let branch = plan
            .reference
            .strip_prefix("refs/heads/")
            .unwrap_or(&plan.reference);
        let message = format!("sync: merge {}/{branch}", plan.remote);
        let made = text(
            runner,
            &[
                "commit-tree",
                py::first_line(&out),
                "-p",
                "HEAD",
                "-p",
                "@{u}",
                "-m",
                &message,
            ],
        )
        .map_err(word)?;
        let id = py::strip(&made);
        let hex = |c: char| matches!(c, '0'..='9' | 'a'..='f');
        if (40..=64).contains(&id.len()) && id.chars().all(hex) {
            Ok(id.to_owned())
        } else {
            // Python's `_compute` passes the output on as the failure word, whatever it is; a short-lived
            // process leaks the one word it prints
            Err(Box::leak(id.to_owned().into_boxed_str()))
        }
    }

    /// `_apply_locked`: step 2, under the commit lock; `busy` when the lock stays busy, a commit landed since step 1
    /// or local changes are in the way (the next commit point retries).
    fn apply_locked(&self, merge: &Merge) -> Result<(), &'static str> {
        let left = self.budget.0.saturating_duration_since(Instant::now());
        let wait = COMMIT_LOCK_WAIT.min(left.saturating_sub(MIN_STEP));
        let Ok(lock) = commit::lock(&self.git_dir, wait) else {
            return Err("busy");
        };
        let result = self.apply_merge(merge);
        locks::release(lock);
        result
    }

    /// `_apply_merge`: `Ok` once HEAD is the new commit.
    fn apply_merge(&self, merge: &Merge) -> Result<(), &'static str> {
        let fixed = Fixed(self.git);
        let store = self.git_dir.parent().unwrap_or(&self.git_dir);
        let ctx = Ctx {
            runner: &fixed,
            store,
            state: self.write_lock_dir.as_deref(),
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |elapsed| elapsed.as_secs_f64());
        commit::drop_stale_index_lock(&self.git_dir, now);
        ctx.finish_interrupted().map_err(|stop| stop_word(&stop))?;
        if ctx.rev("HEAD").map_err(|stop| stop_word(&stop))? != merge.old {
            return Err("busy"); // a commit landed since step 1: the next commit point retries
        }
        if self.integration_unsafe(&fixed) {
            return Err("other");
        }
        if !ctx.apply(merge).map_err(|stop| stop_word(&stop))? {
            self.mark_pending();
            return Err("busy");
        }
        self.clear_diverged()
    }

    /// `_integration_unsafe`: a merge or rebase is stopped, or the index cannot be listed.
    fn integration_unsafe(&self, runner: &dyn Runner) -> bool {
        integration_marker(&self.git_dir)
            || text(runner, &["ls-files", "-u"]).map_or(true, |out| !py::strip(&out).is_empty())
    }

    /// The states that never reach the lock: `no-upstream`, or a lock another sync holds (the pending marker only).
    fn without_lock(&self) -> Option<&'static str> {
        if matches!(self.state, State::NoUpstream) {
            return Some("no-upstream");
        }
        let runner = Limited {
            git: self.git,
            budget: &self.budget,
        };
        match read_plan(&runner) {
            Err(Failed::Timeout) => Some("timeout"),
            Err(Failed::Error) | Ok(None) => Some("no-upstream"),
            Ok(Some(plan)) => {
                if plan.ahead > 0 {
                    self.mark_pending();
                }
                None
            }
        }
    }

    /// `_push_step`: push the branch when it is ahead of its upstream.
    fn push_step(&self, runner: &dyn Runner) -> Option<&'static str> {
        let plan = match read_plan(runner) {
            Err(Failed::Timeout) => return Some("timeout"),
            Err(Failed::Error) | Ok(None) => {
                self.mark_pending();
                return Some("no-upstream");
            }
            Ok(Some(plan)) => plan,
        };
        if plan.ahead == 0 {
            self.clear_pending();
            return None;
        }
        self.mark_pending();
        let result = push(self.git, &self.budget, &plan);
        if result == PUSHED {
            // another session may have committed during the push; no time to check keeps the marker
            if let Ok(Some(after)) = read_plan(runner)
                && after.ahead == 0
            {
                self.clear_pending();
            }
        }
        Some(result)
    }
}

#[cfg(test)]
mod tests;
