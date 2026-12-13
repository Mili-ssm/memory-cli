//! `mem history commit --hook [--detached] [--point start|end]`: the session hook's form (`_history_commit` with
//! `hook` set): silent, always exit 0, a `session <point>` message, one line in the hook log per run (two with
//! `--detached`) and the reason of a failed commit kept under `.git` for the next session start.

use mem_core::config::{self, Env};
use mem_core::platform::safe_io::replace_file;
use mem_core::py;
use mem_core::store_history::auto_state::run_lock_held;
use mem_core::store_history::commit::{FAILED_NAME, IN_PROGRESS_TEXT, Report};
use mem_core::usage::{Json, hook_log};
use std::path::Path;
use std::time::Instant;

/// `REASON_CAP` of `store_history/commit.py`.
const REASON_CAP: usize = 200;

/// What the words `--hook ...` asked.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) struct Hook {
    /// `start` or `end`: the session point that runs the commit.
    pub point: &'static str,
    pub detached: bool,
}

impl Hook {
    /// `session-start` / `session-end`: the name in the hook log.
    fn name(self) -> String {
        format!("session-{}", self.point)
    }
}

/// `_scrubbed`: the reason on one line, every path-like or `user@host` token replaced, capped.
pub(super) fn scrubbed(reason: &str) -> String {
    let tokens: Vec<&str> = reason
        .split(py::is_space)
        .filter(|token| !token.is_empty())
        .map(|token| {
            if token.contains(['/', '@']) {
                "(redacted)"
            } else {
                token
            }
        })
        .collect();
    tokens.join(" ").chars().take(REASON_CAP).collect()
}

/// `_record_commit_result` for a silent run: a failure other than a stopped merge is kept, anything else drops the
/// record. Never fails.
pub(super) fn record_result(root: &Path, report: &Report) {
    let path = root.join(".git").join(FAILED_NAME);
    match report.error.as_deref() {
        Some(reason) if reason != IN_PROGRESS_TEXT => {
            let _ = replace_file(&path, scrubbed(reason).as_bytes(), None);
        }
        _ => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn log(env: &Env, name: &str, phase: Option<&str>, rest: Vec<(&str, Json)>) {
    let mut entry = vec![("hook", Json::Str(name.to_owned()))];
    if let Some(phase) = phase {
        entry.push(("phase", Json::Str(phase.to_owned())));
    }
    entry.extend(rest);
    hook_log::append(env, &entry);
}

/// The `started` record of a detached run: written before anything else, so a killed run shows.
pub(super) fn log_started(env: &Env, hook: Hook) {
    if hook.detached {
        log(env, &hook.name(), Some("started"), Vec::new());
    }
}

/// Whether an automatic curation run holds the store: it commits its own work, so the hook does nothing.
pub(super) fn curation_holds(env: &Env, root: &Path) -> bool {
    run_lock_held(config::data_dir(env).as_deref(), root)
}

/// An automatic curation run holds the store: this run ends at once.
pub(super) fn yields_to_curation(env: &Env, root: &Path, hook: Hook, started: Instant) -> bool {
    if !curation_holds(env, root) {
        return false;
    }
    if hook.detached {
        let done = vec![
            ("ms", elapsed(started)),
            ("committed", Json::Bool(false)),
            ("failed", Json::Bool(false)),
        ];
        log(env, &hook.name(), Some("done"), done);
    }
    true
}

fn elapsed(started: Instant) -> Json {
    Json::Int(i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX))
}

/// The `done` record of a run that committed (or failed to), with the time it took.
pub(super) fn log_done(env: &Env, hook: Hook, started: Instant, report: &Report) {
    let rest = vec![
        ("ms", elapsed(started)),
        ("committed", Json::Bool(report.commit.is_some())),
        ("failed", Json::Bool(report.error.is_some())),
    ];
    log(env, &hook.name(), hook.detached.then_some("done"), rest);
}

#[cfg(test)]
mod tests {
    use super::scrubbed;

    #[test]
    fn a_reason_loses_its_paths_and_hosts() {
        assert_eq!(
            scrubbed("git  failed:\n/home/me/store x@host ok"),
            "git failed: (redacted) (redacted) ok"
        );
        assert_eq!(scrubbed(&"a ".repeat(300)).chars().count(), 200);
        assert_eq!(scrubbed(""), "");
    }
}
