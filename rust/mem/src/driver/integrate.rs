//! `mem-integrate` (`entry/integrate.py`): join loose knowledge notes to the parts of syntheses with two read-only
//! model sessions each. This half serves everything that starts no model: the command line, `status`, `undo`,
//! `run --dry-run`, and [`reconcile`](reconcile::reconcile), the settling of an apply a dead run left (its intent
//! file and journal), which `run` will call first.
//!
//! A real `run` and `--self-check` are not served yet: they end with exit 2 and one line before any lock, folder or
//! write. `MEM_IMPL=python`, an environment that is no text and an installation this port cannot read go to Python.
//!
//! The owner's notes are at stake in `undo` and `reconcile`: a log entry or state file this port cannot read as Python
//! does, or a store changed since the run, is a refusal with nothing written, never a guess.

mod cli;
mod dry_run;
mod reconcile;
mod status;
mod undo;

use crate::driver::env::{self, Package};
use crate::driver::mem_child::Mem;
use crate::driver::refuse;
use crate::protocol::{self, Preflight};
use cli::{Command, Parsed};
use mem_core::config::{self, Env, STORE_MARKER};
use mem_core::files::{is_file, resolve};
use mem_core::headless::mem_child_env;
use mem_core::session::store_dir;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(super) const NAME: &str = "mem-integrate";
/// `codex_pass.WHY_INTEGRATE`.
const WHY_CODEX: &str = "Codex placed 0 of 17 appends in 4 runs, trial 2026-11-27";

/// `entry/integrate.py::main` for the argv `args`: the exit code, or `None` when Python must answer.
#[must_use]
pub fn answer(args: &[OsString], env: &Env) -> Option<i32> {
    if env.get_exact("MEM_IMPL") == Some("python") {
        return None;
    }
    match protocol::preflight(env) {
        Preflight::Go => {}
        Preflight::Refused(refusal) => return Some(refusal.print()),
        Preflight::Defer(_) => return None,
    }
    let given = match cli::parse(args) {
        Parsed::Run(given) => given,
        Parsed::Exit(code) => return Some(code),
    };
    if given.self_check {
        return Some(refuse(
            NAME,
            "--self-check is not served by this binary yet",
        ));
    }
    if let Some(code) =
        crate::driver::codex::refuse_codex_because(NAME, given.runner.as_deref(), env, WHY_CODEX)
    {
        return Some(code);
    }
    let Some(store) = store_of(&given, env) else {
        return Some(2);
    };
    Some(dispatch(&given, &store, env))
}

/// The store the call is about, or `None` (the refusal printed) when there is none.
fn store_of(given: &cli::Args, env: &Env) -> Option<PathBuf> {
    let found = match &given.store {
        Some(raw) => config::expand_user(raw, env)
            .ok()
            .map(|path| resolve(&path)),
        None => config::resolve_store(None, env).ok().flatten(),
    };
    match found {
        Some(store) if is_file(&store.join(STORE_MARKER)) => Some(store),
        other => {
            let shown =
                other.map_or_else(|| "None".to_owned(), |s| s.to_string_lossy().into_owned());
            refuse(NAME, &format!("no store at {shown}"));
            None
        }
    }
}

fn dispatch(given: &cli::Args, store: &Path, env: &Env) -> i32 {
    let Ok(data) = state_of(env) else {
        return crate::driver::refuse(NAME, "no state folder");
    };
    let folder = match store_dir(&data, "integrate", store) {
        Ok(folder) => folder,
        Err(why) => return refuse(NAME, &format!("{why:?}")),
    };
    let auto = match store_dir(&data, "auto", store) {
        Ok(folder) => folder,
        Err(why) => return refuse(NAME, &format!("{why:?}")),
    };
    let places = Places {
        store,
        folder,
        auto,
    };
    if let Some(run_id) = &given.undo {
        return undo::command(&places, env, run_id);
    }
    match given.command {
        Some(Command::Status) => status::command(&places),
        _ if given.dry_run => dry_run::command(&places, env, given.budget.as_deref()),
        _ => refuse(
            NAME,
            "a real run is not served by this binary yet (use --dry-run)",
        ),
    }
}

fn state_of(env: &Env) -> Result<PathBuf, ()> {
    config::state_dir(env).ok_or(())
}

/// Where a call reads and writes: the store, `<state>/integrate/<id>` and the run lock's folder `<state>/auto/<id>`.
pub(super) struct Places<'a> {
    pub store: &'a Path,
    pub folder: PathBuf,
    pub auto: PathBuf,
}

/// What the `mem` calls of a call need: its environment (`run_env`) and the binary beside this one.
pub(super) struct Child {
    env: HashMap<String, String>,
    exe: PathBuf,
}

impl Child {
    /// `None` (the message printed) when the `mem` binary is not beside this one.
    pub(super) fn of(env: &Env, store: &Path) -> Option<Self> {
        let memories = env
            .get_exact("MEM_MEMORIES")
            .filter(|text| !text.is_empty());
        let extra: Vec<(&str, &str)> = memories
            .map(|text| ("MEM_MEMORIES", text))
            .into_iter()
            .collect();
        let session = mem_child_env(env.vars(), store, &extra);
        let package = env::package_of(env).unwrap_or(Package::Absent);
        let Some(exe) = env::sibling_mem() else {
            crate::driver::refuse(NAME, "cannot find the mem binary beside this one");
            return None;
        };
        Some(Self {
            env: env::child_env(session, package.parent()),
            exe,
        })
    }

    pub(super) fn mem<'a>(&'a self, store: &'a Path) -> Mem<'a> {
        Mem {
            exe: &self.exe,
            store,
            env: &self.env,
        }
    }
}
