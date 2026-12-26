//! `mem-corroborate --self-check` (`corroborate/cli.py::self_check`): no model, no program started, nothing left
//! behind. In a temporary folder: the budget, the briefs, the gate of `auto`, the run lock and the folder mode, the
//! tool list of a session, the journal and its undo. `self-check passed` and exit 0, or `self-check failed: WHY`
//! and 1.

use super::ask_file::filled;
use super::auto;
use super::briefs::{
    CHECK_BRIEF, DIGEST_BRIEF, DIGEST_CHECK_BRIEF, FILL_BRIEF, PROPOSE_BRIEF, REWORD_BRIEF,
    VERIFY_BRIEF,
};
use super::journal::{Journal, watch};
use super::shared::DEFAULT_BUDGET;
use super::undo::undo_and_forget;
use crate::driver::jobs;
use crate::driver::start;
use mem_core::config::Env;
use mem_core::corroborate::{SessionLimits, session_spec};
use mem_core::headless;
use mem_core::platform::{files, modes, text_mode};
use std::fs;
use std::path::{Path, PathBuf};

/// The first check that failed, in words.
type Check = Result<(), String>;

fn require(ok: bool, reason: &str) -> Check {
    ok.then_some(()).ok_or_else(|| reason.to_owned())
}

fn said(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn budget() -> Check {
    let near = |given: &str, wanted: f64| {
        (start::setting_budget(Some(given), DEFAULT_BUDGET) - wanted).abs() < f64::EPSILON
    };
    require(
        near("x", DEFAULT_BUDGET) && near("0.6", 0.6) && near("0", DEFAULT_BUDGET),
        "the budget rules",
    )
}

fn briefs() -> Check {
    let (first, out) = (Path::new("brief-input"), Path::new("brief-out"));
    for (template, key) in [
        (PROPOSE_BRIEF, "lessons"),
        (VERIFY_BRIEF, "groups"),
        (FILL_BRIEF, "lessons"),
        (CHECK_BRIEF, "pairs"),
        (REWORD_BRIEF, "lessons"),
        (DIGEST_BRIEF, "topics"),
        (DIGEST_CHECK_BRIEF, "pairs"),
    ] {
        let text = filled(template, &[(key, first), ("out", out)])
            .map_err(|error| format!("a brief: {}", error.error().message))?;
        require(
            text.contains("brief-input") && text.contains("brief-out"),
            "a brief does not name its files",
        )?;
    }
    Ok(())
}

fn gate(tmp: &Path) -> Check {
    let data = tmp.join("data");
    let env = Env::from_pairs([("MEM_DATA", data.to_str().unwrap_or_default())]);
    let args = auto::Args {
        claude: Some("/nonexistent".to_owned()),
        runner: None,
    };
    let cdir = data.join("corroborate");
    require(
        auto::command(&args, &env, &cdir) == 0 && !cdir.exists(),
        "auto ran without the option",
    )
}

fn lock(cdir: &Path) -> Check {
    let take = || jobs::take_lock(cdir).map_err(|error| error.error().message);
    let held = take()?.ok_or("the run lock cannot be taken")?;
    require(take()?.is_none(), "the run lock can be taken twice")?;
    // no POSIX modes on Windows: `has_mode` answers for that
    require(
        modes::has_mode(cdir, 0o700).map_err(said)?,
        "the state folder is not private",
    )?;
    drop(held);
    Ok(())
}

fn tools(tmp: &Path) -> Check {
    let work = tmp.join("w");
    let limits = SessionLimits {
        model: "haiku",
        max_budget: DEFAULT_BUDGET,
    };
    let spec = session_spec("claude", &work, "brief", &tmp.join("s.json"), limits);
    let inside = format!("{}/**)", headless::permission_path(&work));
    let scoped = |tool: &String| {
        ["Read(", "Write(", "Edit("]
            .iter()
            .any(|start| tool.starts_with(start))
            && tool.ends_with(&inside)
    };
    require(
        spec.disallowed.iter().any(|tool| tool == "Bash") && spec.allowed.iter().all(scoped),
        "the tools of a session",
    )
}

/// The journal of a run over `paths`, `change` made between the watch and the commit.
fn journaled(run: &Path, paths: &[PathBuf], change: impl FnOnce() -> std::io::Result<()>) -> Check {
    files::private_dir(run).map_err(said)?;
    let mut journal = Journal::new(run);
    let watched = watch(paths).map_err(|error| error.error().message)?;
    change().map_err(said)?;
    journal
        .commit("check", watched)
        .map_err(|error| error.error().message)
}

fn undo(cdir: &Path, tmp: &Path) -> Check {
    let (a, b) = (tmp.join("a.md"), tmp.join("b.md"));
    let write = |path: &Path, text: &str| fs::write(path, text);
    let text = |path: &Path| fs::read_to_string(path).unwrap_or_default();
    write(&a, "one").map_err(said)?;
    let run = cdir.join("runs").join("x");
    journaled(&run, &[a.clone(), b.clone()], || {
        write(&a, "two").and_then(|()| write(&b, "new"))
    })?;
    undo_and_forget(cdir, &run)?;
    require(
        text(&a) == "one" && !b.exists(),
        "undo did not put the files back",
    )?;
    write(&a, "two").map_err(said)?;
    let second = cdir.join("runs").join("y");
    journaled(&second, std::slice::from_ref(&a), || write(&a, "three"))?;
    write(&a, "edited").map_err(said)?;
    require(
        undo_and_forget(cdir, &second).is_err() && text(&a) == "edited",
        "undo ran over an edited file",
    )
}

fn checks() -> Check {
    let folder = tempfile::Builder::new()
        .prefix("mem-corroborate-check-")
        .tempdir()
        .map_err(said)?;
    let tmp = folder.path();
    let cdir = tmp.join("data").join("corroborate");
    budget()?;
    briefs()?;
    gate(tmp)?;
    lock(&cdir)?;
    tools(tmp)?;
    undo(&cdir, tmp)
}

/// `mem-corroborate --self-check`: the exit code.
pub(super) fn command() -> i32 {
    let (line, code) = match checks() {
        Ok(()) => ("self-check passed".to_owned(), 0),
        Err(why) => (format!("self-check failed: {why}"), 1),
    };
    text_mode::write_stdout(&format!("{line}\n"));
    code
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_checks_pass() {
        assert_eq!(super::checks(), Ok(()));
    }
}
