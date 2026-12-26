//! `run_locked` and `split_one`: the environment and the two effects of a real run, and the order of the steps.

use super::SplitResult;
use super::apply::{apply, write_private};
use super::check::check;
use super::pick::pick;
use super::propose::propose;
use super::reconcile::reconcile;
use super::run::{Run, said};
use crate::driver::Stop;
use crate::driver::env::{self, Package};
use crate::driver::mem_child::Mem;
use crate::driver::session::{self, SESSION_TIMEOUT};
use crate::driver::{Step, os};
use mem_core::config::{self, Env};
use mem_core::headless::mem_child_env;
use mem_core::platform::interrupt;
use mem_core::py::PyError;
use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::session::store_dir;
use mem_core::split_auto::read_intent;
use std::path::Path;

const FAILURE_LINE: usize = 300;

/// One split attempt on `store` with `budget` USD, under the caller's run lock (this never takes it). Anything
/// unexpected after the run folder is made ends as a failure line of the result.
///
/// # Errors
/// What keeps the run from starting (no state folder, no `mem` beside this binary, a run folder that cannot be made)
/// and `KeyboardInterrupt`, which leaves the files as they are for the next run.
pub fn run_locked(store: &Path, env: &Env, claude: &str, budget: f64) -> Step<SplitResult> {
    let data =
        config::state_dir(env).ok_or_else(|| PyError::new("RuntimeError", "no state folder"))?;
    let folder = store_dir(&data, "split", store)
        .map_err(|why| PyError::new("OSError", format!("{why:?}")))?;
    // `run_env`: aimed at this store only; a configured memories folder is kept
    let memories = env
        .get_exact("MEM_MEMORIES")
        .filter(|text| !text.is_empty());
    let extra: Vec<(&str, &str)> = memories
        .map(|text| ("MEM_MEMORIES", text))
        .into_iter()
        .collect();
    let session_env = mem_child_env(env.vars(), store, &extra);
    let package = env::package_of(env).unwrap_or(Package::Absent);
    let exe = env::sibling_mem()
        .ok_or_else(|| PyError::new("OSError", "cannot find the mem binary beside this one"))?;
    let child_env = env::child_env(session_env.clone(), package.parent());
    let mem = Mem {
        exe: &exe,
        store,
        env: &child_env,
    };
    let call = |args: &[&str]| mem.call(args);
    let session = |cmd: &[String], work: &Path, log: &Path| {
        session::run(cmd, work, &session_env, SESSION_TIMEOUT, log)
    };
    let mut run = Run::new(store, folder, claude, budget, &package, &call, &session)?;
    attempt(&mut run)?;
    Ok(run.result)
}

/// The steps of a run; an error that is no interrupt becomes a failure line.
pub(super) fn attempt(run: &mut Run) -> Step<()> {
    // a malformed intent goes to `reconcile`, which keeps it: nothing may write over it
    let body = if matches!(read_intent(&run.folder), Ok(None)) {
        split_one(run)
    } else {
        reconcile(run).and_then(|go_on| if go_on { split_one(run) } else { Ok(()) })
    };
    match body {
        Err(stop) if !matches!(stop, Stop::Interrupted(_)) && interrupt::requested().is_none() => {
            let error = stop.error();
            let text = format!("{}: {}", error.name, error.message);
            run.fail(&text.chars().take(FAILURE_LINE).collect::<String>())
        }
        other => other,
    }
}

fn split_one(run: &mut Run) -> Step<()> {
    let Some(info) = pick(run)? else {
        return Ok(());
    };
    let Some(proposal) = propose(run, &info)? else {
        return Ok(());
    };
    if run.halted {
        return Ok(());
    }
    let file = run.root.join("proposal.json");
    let text = dumps_with(&proposal, Mode::Utf8, Layout::default());
    write_private(&file, &text).map_err(os(&file))?;
    let previewed = run.mem(&["--preview", &file.to_string_lossy()])?;
    if previewed.code != 0 {
        // the editor's proposal breaks a check: declined for this snapshot, and visible
        run.decline(&info, "the preview refused the proposal")?;
        return run.fail(&format!("split preview refused: {}", said(&previewed)));
    }
    if !check(run, &info, &proposal)? || run.halted {
        return Ok(());
    }
    apply(run, &proposal, &file)
}
