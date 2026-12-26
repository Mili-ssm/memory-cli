//! The files of one store's automatic runs (`State`, `<state folder>/auto/<id>`), what they say about the count
//! window and the retry marks, and the `mem curate` questions of the gates.

use super::phases::Phase;
use crate::driver::Step;
use crate::driver::Stop;
use crate::driver::env::{self, Package};
use crate::driver::jobs::{self, truncate_failure};
use crate::driver::mem_child::Mem;
use crate::driver::run as kit;
use mem_core::config::{self, Env};
use mem_core::headless::mem_child_env;
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError};
use mem_core::session::store_dir;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

pub(super) type Status = Vec<(String, PyValue)>;

pub(super) fn get<'a>(status: &'a [(String, PyValue)], key: &str) -> Option<&'a PyValue> {
    status.iter().find(|(name, _)| name == key).map(|(_, v)| v)
}

/// The environment the run reads, the store's state folder and what a `mem` call of the gates needs.
pub(super) struct State {
    pub store: PathBuf,
    /// The data folder (`jobs.state_dir`).
    pub data: PathBuf,
    /// `<data>/auto/<id>`.
    pub dir: PathBuf,
    /// The environment of the `mem` calls (`mem_child.session_env`, as `resources.child_env` passes it on).
    child_env: HashMap<String, String>,
    exe: PathBuf,
}

impl State {
    /// # Errors
    /// No state folder, or no `mem` beside this binary.
    pub(super) fn of(env: &Env, store: &Path) -> Step<Self> {
        let data = config::state_dir(env)
            .ok_or_else(|| PyError::new("RuntimeError", "no state folder"))?;
        let dir = store_dir(&data, "auto", store)
            .map_err(|why| PyError::new("OSError", format!("{why:?}")))?;
        let package = env::package_of(env).unwrap_or(Package::Absent);
        let exe = env::sibling_mem()
            .ok_or_else(|| PyError::new("OSError", "cannot find the mem binary beside this one"))?;
        let session = mem_child_env(env.vars(), store, &[]);
        Ok(Self {
            store: store.to_owned(),
            data,
            dir,
            child_env: env::child_env(session, package.parent()),
            exe,
        })
    }

    pub(super) fn mem(&self) -> Mem<'_> {
        Mem {
            exe: &self.exe,
            store: &self.store,
            env: &self.child_env,
        }
    }

    /// The status file; empty when there is none. A file that cannot be used is an error: nothing is written over it.
    pub(super) fn status(&self) -> Step<Status> {
        jobs::read_status(&self.dir)
            .map_err(PyError::value)
            .map_err(Stop::from)
    }

    pub(super) fn save(&self, changes: Vec<(&str, PyValue)>) -> Step<()> {
        jobs::save_status(&self.dir, changes, true).map(|_| ())
    }

    /// Records written since the last run ended (or the last curation pass, whichever is later).
    pub(super) fn count_new(&self) -> Step<i64> {
        let status = self.status()?;
        let since = window_start(&status)
            .and_then(|value| jobs::number(Some(value)))
            .unwrap_or(0.0);
        let found = self
            .mem()
            .call(&["curate", "--new-since", &py::repr_float(since)])?;
        let text = py::strip(&found.stdout);
        let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        if found.code != 0 || !digits {
            return Err(failed("mem curate --new-since", &found.stderr));
        }
        Ok(text.parse().unwrap_or(i64::MAX))
    }

    pub(super) fn open_run(&self, now: f64) -> Step<PathBuf> {
        kit::open_run_folder(&self.dir, now)
    }
}

pub(super) fn failed(what: &str, stderr: &str) -> Stop {
    Stop::Refused(format!(
        "{what} failed: {}",
        truncate_failure(py::strip(stderr))
    ))
}

/// `window_start`: `window` (set by a full run at its end, kept by retry-only runs), else the end of the last run,
/// else its start.
pub(super) fn window_start(status: &[(String, PyValue)]) -> Option<&PyValue> {
    ["window", "finished", "started"]
        .iter()
        .find_map(|key| get(status, key).filter(|value| value.truthy()))
}

/// The phases the last run left marked for retry (only names this build knows).
pub(super) fn marked(status: &[(String, PyValue)]) -> BTreeSet<Phase> {
    let Some(PyValue::List(found)) = get(status, "retry") else {
        return BTreeSet::new();
    };
    Phase::ALL
        .into_iter()
        .filter(|phase| {
            found
                .iter()
                .any(|name| matches!(name, PyValue::Str(text) if text == phase.name()))
        })
        .collect()
}

/// A retry-only run ended with failures: the marks wait for the next full run.
pub(super) fn held(status: &[(String, PyValue)]) -> bool {
    get(status, "retry_held") == Some(&PyValue::Bool(true))
}

/// The names of `phases`, sorted, joined by `, `.
pub(super) fn names(phases: &BTreeSet<Phase>) -> String {
    let mut names: Vec<&str> = phases.iter().map(|phase| phase.name()).collect();
    names.sort_unstable();
    names.join(", ")
}
