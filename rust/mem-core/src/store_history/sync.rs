//! Mirrors `memory_cli/core/store_history/sync.py` (`push_listed`, `_plan`, `_run_fetch`, `_run_push`, `_push_step`,
//! `_under_push_lock`, `_sync_checked`, `sync`) for a store whose upstream holds nothing the store lacks. A sync
//! that would merge (the upstream is ahead) stays in Python: [`start`] hands it over before anything is written.
//!
//! Python syncs after the commit; this port reads first and writes after, so a hand-over leaves no trace:
//!
//! 1. [`start`], before the commit: reads the integration state and the upstream, looks at the push lock without
//!    taking it, runs the fetch (it only moves remote-tracking refs, and Python fetches again after a hand-over)
//!    and counts what the upstream has that the store lacks. Anything this port cannot answer as Python does is a
//!    [`Start::Handover`].
//! 2. [`Sync::finish`], after the commit: the pending marker, the push lock, the push, the outcome word.
//!
//! The merge driver (`ensure_merge_driver`) names the Python interpreter, which only Python knows: a store that is
//! not yet equipped with it is handed over, an equipped one needs no write (every sync that merges rewrites it
//! first, and a merge stays in Python).
//!
//! Known differences, accepted (Task 12z): the fetch runs before the push lock is taken (Python fetches under it), so a
//! sync racing another session's may word a ref-lock failure where Python would find the lock busy and stay silent;
//! Python's `_group_dies_with_us` (the push's process group killed on SIGTERM, SIGINT or SIGHUP) is not ported, so an
//! interrupted `mem` leaves its git child to finish or time out on its own.
//!
//! Decisions are pure ([`failure_word`], [`usable`], [`clamp`]); git and the files sit at the edges behind [`Git`].

use super::commit::integration_marker;
use super::git_run::{Fault, Output, Process, Runner};
use crate::config::{self, Env};
use crate::files;
use crate::platform::locks;
use crate::py;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// `SYNC_BUDGET`: a whole sync, counted from the start of the commit point.
pub const BUDGET: Duration = Duration::from_secs(25);
/// `git_run.MIN_STEP`: a step is not started with less time left than this.
pub const MIN_STEP: Duration = Duration::from_secs(2);
const FETCH_TIMEOUT: Duration = Duration::from_secs(8);
const PUSH_TIMEOUT: Duration = Duration::from_secs(15);
const CALL_TIMEOUT: Duration = Duration::from_secs(10);
pub const PUSH_FILE: &str = "push";
pub const PUSH_LOCK_NAME: &str = "mem-push.lock";
pub const PENDING_NAME: &str = "mem-push-pending";
pub const DIVERGED_NAME: &str = "mem-diverged";
pub const PUSHED: &str = "pushed";
const DRIVER: &str = "mem-memory";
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

/// A git call that did not give text: `GitTimeoutError` or any other `GitError`.
enum Failed {
    Timeout,
    Error,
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

/// Whether the store already has the merge driver Python registers: the two config keys and both attribute lines.
fn equipped(runner: &dyn Runner, git_dir: &Path) -> Result<bool, Failed> {
    let set = |key: &str| match text(runner, &["config", "--get", key]) {
        Ok(value) => Ok(!py::strip(&value).is_empty()),
        Err(Failed::Error) => Ok(false),
        Err(Failed::Timeout) => Err(Failed::Timeout),
    };
    if !set(&format!("merge.{DRIVER}.name"))? || !set(&format!("merge.{DRIVER}.driver"))? {
        return Ok(false);
    }
    let have = fs::read(git_dir.join("info").join("attributes"))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default();
    let have = py::splitlines(&have);
    Ok(ATTRIBUTES.iter().all(|line| have.contains(line)))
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
    /// `fetched` is the failure word of the fetch, `None` after a good one.
    Open { fetched: Option<&'static str> },
}

/// A sync ready to finish after the commit.
pub struct Sync<'a> {
    git: &'a dyn Git,
    git_dir: PathBuf,
    budget: Budget,
    state: State,
}

/// The read side of the sync, before the commit. `now` is the start of the commit point (the budget's origin).
#[must_use]
pub fn start<'a>(store: &Path, env: &Env, git: &'a dyn Git, now: Instant) -> Start<'a> {
    if !push_listed(store, env) {
        return Start::Skip;
    }
    let git_dir = store.join(".git");
    let budget = Budget(now + BUDGET);
    let state = match early(&git_dir, git, &budget) {
        Ok(state) => state,
        Err(reason) => return Start::Handover(reason),
    };
    Start::Ready(Sync {
        git,
        git_dir,
        budget,
        state,
    })
}

fn early(git_dir: &Path, git: &dyn Git, budget: &Budget) -> Result<State, &'static str> {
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
    if !equipped(&runner, git_dir).map_err(timed_out)? {
        return Err("the merge driver is not registered in the store");
    }
    let fetched = fetch(git, budget, &plan);
    if fetched.is_none() {
        let behind = text(&runner, &["rev-list", "--count", "HEAD..@{u}"])
            .ok()
            .and_then(|count| py::strip(&count).parse::<u64>().ok())
            .ok_or("the upstream could not be compared")?;
        if behind > 0 {
            return Err("the upstream has commits the store lacks: the merge is Python's");
        }
    }
    Ok(State::Open { fetched })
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
        let State::Open { fetched } = self.state else {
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
        let outcome = fetched.or_else(|| {
            let _ = fs::remove_file(self.marker(DIVERGED_NAME)); // in step again
            self.push_step(&runner, &plan)
        });
        locks::release(lock);
        outcome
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
    fn push_step(&self, runner: &dyn Runner, plan: &Plan) -> Option<&'static str> {
        if plan.ahead == 0 {
            self.clear_pending();
            return None;
        }
        let result = push(self.git, &self.budget, plan);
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
