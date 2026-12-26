//! The proposing and verifying sessions of a run, or a reviewed groups file in their place (`_run_checked`,
//! `_propose`, `_verify`, `_judge_file`, `_judge_sessions`).

use super::ask::{PROPOSE_MODEL, StopError, VERIFY_MODEL, missing_codex, read_object, run_on};
use super::ask_file::filled;
use super::briefs::{PROPOSE_BRIEF, VERIFY_BRIEF};
use super::journal::write_private;
use super::run::{Fail, Run};
use crate::driver::run as kit;
use crate::driver::start;
use mem_core::corroborate::{
    Judged, Lesson, Pairs, SessionLimits, session_spec, validate_groups, validate_verdicts,
    verification_lines, without_refused,
};
use mem_core::py::json::value::PyValue;
use mem_core::runner::Runner;
use std::path::Path;

#[derive(Clone, Copy)]
enum Stage {
    Propose,
    Verify,
}

impl Stage {
    /// Its name, what it is doing, its model and the file it answers in.
    fn words(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Propose => ("propose", "proposing", PROPOSE_MODEL, "groups.json"),
            Self::Verify => ("verify", "verifying", VERIFY_MODEL, "verdicts.json"),
        }
    }
}

/// The folder of one stage under the run folder, with its input file.
fn stage_folder(
    root: &Path,
    name: &str,
    file: &str,
    text: &str,
) -> Result<std::path::PathBuf, Fail> {
    let work = root.join(name);
    make_private(&work)?;
    put(&work.join(file), text)?;
    Ok(work)
}

/// Each line with its newline, as the input files of the sessions hold them.
pub(super) fn as_lines(lines: &[String]) -> String {
    lines
        .iter()
        .flat_map(|line| [line.as_str(), "\n"])
        .collect()
}

fn make_private(folder: &Path) -> Result<(), Fail> {
    mem_core::platform::files::private_dir(folder).map_err(|error| Fail::io(folder, &error))
}

fn put(path: &Path, text: &str) -> Result<(), Fail> {
    write_private(path, text.as_bytes()).map_err(|error| Fail::io(path, &error))
}

/// One session of a stage: its cost goes to the line, a failed one stops the run.
fn session(run: &mut Run<'_>, work: &Path, brief: &str, stage: Stage) -> Result<(), Fail> {
    let (name, doing, model, out_name) = stage.words();
    if run.spend.spent_up(&run.process) {
        return Err(StopError {
            short: "token cap",
            detail: format!(
                "the {doing} session did not start: {} tokens reached the cap",
                run.spend.tokens
            ),
        }
        .into());
    }
    let settings = work.parent().unwrap_or(work).join("settings.json");
    let limits = SessionLimits {
        model,
        max_budget: run.budget,
    };
    let spec = session_spec(&run.claude, work, brief, &settings, limits);
    let out = work.join(out_name);
    let done = run_on(&mut run.spend, &run.process, work, &spec, Some(&out))?;
    run.line.cost += done.cost;
    run.line.tokens = run.spend.tokens;
    let codex = run.spend.runner == Runner::Codex;
    let spent = if codex {
        format!("tokens={}", done.tokens)
    } else {
        format!("cost={:.3}", done.cost)
    };
    run.log(&format!(
        "{name}: has_result={} error={} {spent}",
        done.has_result, done.error
    ));
    if done.has_result && !done.error {
        return Ok(());
    }
    let what = match (done.has_result, codex) {
        (false, true) => "ended without a result",
        (false, false) => "ended without a cost report",
        (true, _) => "failed",
    };
    Err(StopError {
        short: "session error",
        detail: format!("the {doing} session {what}{}", done.because),
    }
    .into())
}

fn answer(path: &Path) -> PyValue {
    read_object(path).unwrap_or(PyValue::Null)
}

fn holds_list(data: &PyValue, key: &str) -> bool {
    matches!(data.get(key), Some(PyValue::List(_)))
}

fn propose(run: &mut Run<'_>, root: &Path, lines: &str) -> Result<PyValue, Fail> {
    let work = stage_folder(root, "propose", "lessons.txt", lines)?;
    let out = work.join("groups.json");
    let input = work.join("lessons.txt");
    let brief = filled(PROPOSE_BRIEF, &[("lessons", &input), ("out", &out)])?;
    session(run, &work, &brief, Stage::Propose)?;
    Ok(answer(&out))
}

/// The verifying session over the proposed groups: what was kept and why the rest was not.
fn verify(
    run: &mut Run<'_>,
    root: &Path,
    judged: &mut Judged,
    lessons: &[Lesson],
) -> Result<(), Fail> {
    let text = as_lines(&verification_lines(&judged.proposed, lessons));
    let work = stage_folder(root, "verify", "groups.txt", &text)?;
    let out = work.join("verdicts.json");
    let input = work.join("groups.txt");
    let brief = filled(VERIFY_BRIEF, &[("groups", &input), ("out", &out)])?;
    session(run, &work, &brief, Stage::Verify)?;
    let data = answer(&out);
    judged.incomplete |= !holds_list(&data, "verdicts");
    (judged.kept, judged.vreasons) = validate_verdicts(&data, &judged.proposed);
    judged.verdicts = data;
    Ok(())
}

/// A reviewed groups file: no sessions, every valid group is kept.
pub(super) fn from_file(groups_file: &Path, lessons: &[Lesson]) -> Judged {
    let proposal = answer(groups_file);
    let (proposed, reasons) = validate_groups(&proposal, lessons);
    Judged {
        proposal,
        kept: proposed.clone(),
        proposed,
        reasons,
        vreasons: Vec::new(),
        verdicts: PyValue::Null,
        incomplete: false,
    }
}

/// `lines` is the text of the lessons file.
pub(super) fn from_sessions(
    run: &mut Run<'_>,
    root: &Path,
    lessons: &[Lesson],
    lines: &str,
    marks: &Pairs,
) -> Result<Judged, Fail> {
    if run.spend.runner == Runner::Claude && run.claude.is_empty() {
        return Err(StopError {
            short: "no claude",
            detail: start::NO_CLAUDE.to_owned(),
        }
        .into());
    }
    if let Some(missing) = missing_codex(&run.spend, &run.process) {
        return Err(StopError {
            short: "no codex",
            detail: missing.to_owned(),
        }
        .into());
    }
    crate::driver::uninterrupted()?;
    let settings = root.join("settings.json");
    kit::write_settings(&settings, Vec::new()).map_err(|error| Fail::io(&settings, &error))?;
    let proposal = propose(run, root, lines)?;
    let incomplete = !holds_list(&proposal, "groups");
    let (proposed, reasons) = validate_groups(&proposal, lessons);
    let mut judged = Judged {
        proposal,
        proposed: without_refused(proposed, lessons, marks),
        reasons,
        kept: Vec::new(),
        vreasons: Vec::new(),
        verdicts: PyValue::Null,
        incomplete,
    };
    if !judged.proposed.is_empty() {
        verify(run, root, &mut judged, lessons)?;
    }
    Ok(judged)
}
