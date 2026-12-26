//! `mem-integrate --self-check` (`entry/integrate_self_check.py`): no model, no cost, nothing left behind. Python
//! also runs the whole flow against a fake `claude` on a store it builds; this port does not (ruling P3, plan
//! 2026-12-18-memory-cli-pipelines-port-design): it proves in process, in a temporary folder and without starting a
//! program, the briefs, the answer parser, the budget, the run lock, the tool list of a session and the rules of the
//! flow that need no process: which rows two answers agree on, and how a leftover intent is settled. The process
//! tests of `run` against a fake `claude` cover the flow.
//!
//! Its last line and exit code are Python's: `self-check passed` and 0, or `self-check failed: WHY` and 1, on stdout.

use super::dry_run::DEFAULT_BUDGET;
use super::reconcile::{Job, reconcile};
use super::run::{brief_text, check_input};
use crate::driver::env::{self, Package};
use crate::driver::jobs;
use crate::driver::mem_child::Done;
use crate::driver::session::session_spec;
use crate::driver::start;
use mem_core::config::Env;
use mem_core::headless;
use mem_core::integrate::answers::answer_lines;
use mem_core::integrate::plan::{
    Candidate, Note, Part, agreed, ignored_lines, offered_of, placement_rows, row_line,
};
use mem_core::integrate::state::{
    Intent, RunRecord, delete_intent, read_done, read_intent, write_intent,
};
use mem_core::platform::text_mode;
use mem_core::py::json::value::{PyValue, parse_value};
use std::path::Path;

/// The first check that failed, in words.
type Check = Result<(), String>;

const ROW: &str = "new-note | s:alpha#basics | append | ab12cd34ef";
const OTHER_ROW: &str = "old-note | s:alpha#basics | append | ab12cd34ef";

fn require(ok: bool, reason: &str) -> Check {
    ok.then_some(()).ok_or_else(|| reason.to_owned())
}

/// `_check_briefs`.
fn briefs(package: &Package) -> Check {
    for name in ["place", "check"] {
        let input = Path::new("/tmp/input.json");
        let text = brief_text(package, name, input)
            .map_err(|error| format!("the {name} brief: {}", error.error().message))?;
        require(
            text.contains("/tmp/input.json"),
            &format!("the {name} brief does not name its input file"),
        )?;
    }
    Ok(())
}

/// `_check_parser`.
fn parser() -> Check {
    let fenced = format!("```\n{ROW}\n```");
    require(
        answer_lines(&fenced) == Some(vec![ROW.to_owned()]),
        "a good answer was refused",
    )?;
    require(
        answer_lines("none") == Some(vec!["none".to_owned()]),
        "`none` was refused",
    )?;
    require(
        answer_lines("I think n fits.").is_none(),
        "a malformed answer was accepted",
    )?;
    require(
        answer_lines(&format!("none\n{ROW}")).is_none(),
        "`none` with a row was accepted",
    )
}

/// The budget rules: a number above 0, else the default.
fn budget() -> Check {
    let near = |given: Option<&str>, wanted: f64| {
        (start::setting_budget(given, DEFAULT_BUDGET) - wanted).abs() < f64::EPSILON
    };
    require(
        near(None, 0.5) && near(Some("0.6"), 0.6) && near(Some("0"), 0.5) && near(Some("inf"), 0.5),
        "the budget rules",
    )
}

/// The run lock: taken once, refused to a second taker, free again once released.
fn lock(tmp: &Path) -> Check {
    let dir = tmp.join("auto");
    let held = jobs::take_lock(&dir)
        .ok()
        .flatten()
        .ok_or("the run lock cannot be taken")?;
    let second_refused = matches!(jobs::take_lock(&dir), Ok(None));
    drop(held);
    require(
        second_refused,
        "a second taker of the run lock was not refused",
    )?;
    let again = jobs::take_lock(&dir).ok().flatten();
    let freed = again.is_some();
    if let Some(file) = again {
        drop(file);
    }
    require(freed, "the run lock was not released")
}

/// The tools of a session: `Read` only, inside its work folder; no shell, no web.
fn session_tools(tmp: &Path) -> Check {
    let work = tmp.join("work");
    let spec = session_spec("claude", &work, "brief", &tmp.join("s.json"), 0.5);
    let cmd = headless::command(&spec);
    let shown = headless::permission_path(&work);
    let only_reads = spec
        .allowed
        .iter()
        .all(|rule| rule.starts_with("Read(") && rule.contains(&shown));
    require(
        spec.tools.as_deref() == Some(&["Read".to_owned()][..])
            && only_reads
            && !spec.allowed.is_empty()
            && spec.disallowed.iter().any(|tool| tool == "Bash")
            && cmd.iter().any(|arg| arg == "--disallowedTools"),
        "the tool list of the session",
    )
}

fn candidate() -> Result<Candidate, String> {
    let Ok(Some(PyValue::List(units))) =
        parse_value(r#"[{"n": 1, "text": "Values have one owner."}]"#)
    else {
        return Err("the fixture units".to_owned());
    };
    let note = |handle: &str| Note {
        handle: handle.to_owned(),
        digest: format!("digest-{handle}"),
        claim: "A claim.".to_owned(),
    };
    Ok(Candidate {
        synthesis: "alpha".to_owned(),
        notes: vec![note("new-note"), note("old-note")],
        parts: vec![Part {
            section: "basics".to_owned(),
            fingerprint: "ab12cd34ef".to_owned(),
            units,
        }],
    })
}

/// The rows two answers agree on: what place proposes and `placement_rows` keeps, and what check lists too.
fn agreement() -> Check {
    let cand = candidate()?;
    let offered = offered_of(&cand);
    let lines = |texts: &[&str]| texts.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>();
    let (rows, refused) = placement_rows(&lines(&[ROW, OTHER_ROW]), &offered);
    require(
        rows.len() == 2 && refused.is_empty(),
        "a good row was refused",
    )?;
    let stale = "new-note | s:alpha#basics | append | 0000000000";
    let (rows_stale, refused) = placement_rows(&lines(&[stale]), &offered);
    require(
        rows_stale.is_empty() && refused.len() == 1,
        "a row for a changed part was kept",
    )?;
    let both = agreed(&rows, &format!("{ROW}\n{OTHER_ROW}"));
    require(
        both.as_ref().map(Vec::len) == Some(2),
        "two agreeing answers were not kept",
    )?;
    let one = agreed(&rows, &format!("```\n{OTHER_ROW}\n```"));
    require(
        one.as_ref()
            .is_some_and(|kept| kept.len() == 1 && row_line(&kept[0]) == OTHER_ROW),
        "a row the check did not list was kept",
    )?;
    require(
        agreed(&rows, "none") == Some(Vec::new()),
        "`none` of the check was not read as no row",
    )?;
    require(
        agreed(&rows, &format!("none\n{ROW}")).is_none(),
        "`none` with a row was accepted by the check",
    )?;
    require(
        agreed(&rows[..1], OTHER_ROW).is_none(),
        "a check answer that lists no proposed row decided something",
    )?;
    require(
        ignored_lines(&rows[..1], &format!("{ROW}\n{OTHER_ROW}")) == [OTHER_ROW],
        "a row place never proposed was not ignored",
    )?;
    let shown = check_input(&cand, &rows).map_err(|error| error.error().message)?;
    require(
        matches!(shown.get("rows"), Some(PyValue::List(items)) if items.len() == 2),
        "the check input does not list the proposed rows",
    )
}

fn intent() -> Intent {
    Intent {
        group: "g1".to_owned(),
        synthesis: "alpha".to_owned(),
        notes: vec![("new-note".to_owned(), "digest-new-note".to_owned())],
        run_id: "run".to_owned(),
    }
}

/// An intent is never overwritten, and a dead run's intent is settled by the curation log: a committed group is
/// recorded and its notes done, an uncommitted one is dropped and its notes stay eligible.
fn intents(tmp: &Path) -> Check {
    let folder = tmp.join("state");
    let store = tmp.join("store");
    let root = folder.join("run");
    for path in [&store, &root] {
        std::fs::create_dir_all(path).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    write_intent(&folder, &intent()).map_err(|_| "an intent could not be written".to_owned())?;
    require(
        matches!(write_intent(&folder, &intent()), Err(Ok(_))),
        "an intent was overwritten",
    )?;
    let calls = std::cell::Cell::new(0_usize);
    let mem = |_: &[&str]| {
        calls.set(calls.get() + 1);
        Ok(Done {
            code: 0,
            stdout: String::new(),
            stderr: String::new(),
        })
    };
    let settle = |committed: bool| -> Result<RunRecord, String> {
        let log = if committed {
            "{\"handle\": \"s/alpha.md\", \"group\": \"g1\", \"before\": \"x\"}\n"
        } else {
            ""
        };
        std::fs::write(store.join(".curation-log"), log).map_err(|error| error.to_string())?;
        let mut job = Job {
            store: &store,
            folder: folder.clone(),
            root: root.clone(),
            record: RunRecord::new("run", "t"),
            mem: &mem,
        };
        let settled = reconcile(&mut job).map_err(|error| error.text())?;
        require(settled, "a leftover intent was not settled")?;
        Ok(job.record)
    };
    let record = settle(false)?;
    let done = read_done(&folder).map_err(|why| why.0)?;
    require(
        record.groups.is_empty() && done.is_empty() && read_intent(&folder) == Ok(None),
        "an uncommitted intent marked notes done or stayed",
    )?;
    write_intent(&folder, &intent()).map_err(|_| "an intent could not be written".to_owned())?;
    let record = settle(true)?;
    let done = read_done(&folder).map_err(|why| why.0)?;
    require(
        record.groups.len() == 1
            && done.is_done("new-note", "digest-new-note")
            && read_intent(&folder) == Ok(None),
        "a committed intent was not recorded and marked done",
    )?;
    delete_intent(&folder).map_err(|error| error.text())?;
    require(
        calls.get() == 0,
        "reconcile called mem with no pending journal",
    )
}

fn checks(package: &Package, tmp: &Path) -> Check {
    briefs(package)?;
    parser()?;
    budget()?;
    lock(tmp)?;
    session_tools(tmp)?;
    agreement()?;
    intents(tmp)
}

/// The exit code once every check ran in a temporary folder, or `None` for what Python must answer (an installation
/// this port cannot read, no folder to work in): nothing is left behind then.
pub(super) fn answer(env: &Env) -> Option<i32> {
    let package = env::package_of(env)?;
    let tmp = tempfile::Builder::new()
        .prefix("mem-integrate-check-")
        .tempdir()
        .ok()?;
    Some(match checks(&package, tmp.path()) {
        Ok(()) => {
            text_mode::write_stdout("self-check passed\n");
            0
        }
        Err(why) => {
            text_mode::write_stdout(&format!("self-check failed: {why}\n"));
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{agreement, budget, checks, intents, parser, session_tools};
    use crate::driver::env::Package;

    #[test]
    fn the_in_process_checks_hold() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(parser(), Ok(()));
        assert_eq!(budget(), Ok(()));
        assert_eq!(session_tools(tmp.path()), Ok(()));
        assert_eq!(agreement(), Ok(()));
        assert_eq!(intents(tmp.path()), Ok(()));
    }

    #[test]
    fn every_check_passes_with_the_embedded_briefs_and_leaves_nothing_in_its_folder_but_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(checks(&Package::Absent, tmp.path()), Ok(()));
    }
}
