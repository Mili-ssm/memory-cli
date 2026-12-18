//! Steps 4 and 5, the verdicts (`verdict_input`, `verdict_step`, `apply`): a Haiku session that reads the evidence and
//! writes its verdicts, and the marks and findings those verdicts allow, run as `mem` calls. The session reads and
//! writes inside its own folder only. Nothing it says is applied unless `mem_core::research` accepts the row.

use super::memory::file_cmd;
use super::run::{Context, Flow, Halt, Run};
use super::text::render;
use crate::driver::mem_child::{Done, NotRun};
use crate::driver::{Step, os};
use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::py::json::value::{PyValue, parse_value};
use mem_core::research::{
    Checked, Command, CommandResult, Entry, Item, Report, SourceKind, Stance, WebInput, mem_argv,
    plan_commands,
};
use std::fs;
use std::path::Path;
use std::time::Duration;

const BRIEF: &str = include_str!("../../../../../memory_cli/synthesize/briefs/verdict-brief.md");
/// One applied `mem` call (`ApplyOptions.timeout`).
const APPLY_TIMEOUT: Duration = Duration::from_secs(120);

fn text(value: &str) -> PyValue {
    PyValue::Str(value.to_owned())
}

/// An entry as `check_rows` writes it in Python: its item, URL, stance, source kind and passages.
pub(super) fn entry_json(entry: &Entry) -> PyValue {
    let stance = match entry.stance {
        Stance::Supports => "supports",
        Stance::Contradicts => "contradicts",
    };
    let kind = match entry.source_kind {
        SourceKind::Official => "official",
        SourceKind::Paper => "paper",
        SourceKind::Other => "other",
    };
    PyValue::Dict(vec![
        ("item".to_owned(), text(&entry.item)),
        ("url".to_owned(), text(&entry.url)),
        ("stance".to_owned(), text(stance)),
        ("source_kind".to_owned(), text(kind)),
        (
            "passages".to_owned(),
            PyValue::List(entry.passages.iter().map(|each| text(each)).collect()),
        ),
    ])
}

/// `verdict_input`: the question, the claims sent to the web and the evidence found.
pub(super) fn input(question: &str, web: &WebInput, checked: &Checked) -> PyValue {
    let notes = web
        .items()
        .iter()
        .filter_map(|item| match item {
            Item::Claim { handle, .. } => Some(PyValue::Dict(vec![
                ("note".to_owned(), text(handle)),
                ("claim".to_owned(), text(item.text())),
            ])),
            Item::Question { .. } => None,
        })
        .collect();
    PyValue::Dict(vec![
        ("question".to_owned(), text(question)),
        ("notes".to_owned(), PyValue::List(notes)),
        (
            "evidence".to_owned(),
            PyValue::List(checked.entries().iter().map(entry_json).collect()),
        ),
    ])
}

/// `json.dumps(value, ensure_ascii=False, indent=1)`.
pub(super) fn dumps_utf8(value: &PyValue) -> String {
    dumps_with(value, Mode::Utf8, Layout::indented(1))
}

fn write(path: &Path, content: &str) -> Step<()> {
    fs::write(path, content).map_err(os(path))
}

/// `verdict_step`: the verdicts the session wrote, as a JSON object.
pub(super) fn step(run: &mut Run, ctx: &Context, data: &PyValue) -> Flow<PyValue> {
    let folder = run.step_dir("verdict")?;
    let work = folder.join("work");
    let (given, wanted) = (work.join("input.json"), work.join("verdicts.json"));
    write(&given, &dumps_utf8(data))?;
    let prompt = render(
        BRIEF,
        &[
            ("INPUT_FILE", &given.to_string_lossy()),
            ("VERDICTS_FILE", &wanted.to_string_lossy()),
        ],
    );
    let cmd = file_cmd(ctx, &prompt, &work, run.gate(None)?);
    run.session("verdict", &cmd, &work, &ctx.session_env, &prompt)?;
    let read = fs::read(&wanted)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| parse_value(&text).ok().flatten());
    match read {
        None => Err(Halt::Stop(
            "the verdict session wrote no valid verdicts.json".to_owned(),
        )),
        Some(verdicts @ PyValue::Dict(_)) => Ok(verdicts),
        Some(_) => Err(Halt::Stop("verdicts.json is not a JSON object".to_owned())),
    }
}

/// What applying the verdicts came to; `Interrupted` leaves nothing recorded, as Python leaves it.
pub(super) fn apply(
    ctx: &Context,
    verdicts: &PyValue,
    checked: &Checked,
    web: &WebInput,
) -> Result<Report, Halt> {
    let plan = plan_commands(verdicts, checked, web);
    let runner = ctx.mem();
    let root = ctx.store.to_string_lossy().into_owned();
    let mut applier = Applier::default();
    let report = plan.run(|command: &Command| {
        applier.one(|| {
            let argv = mem_argv(&[], Some(&root), command);
            let pieces: Vec<&str> = argv.iter().map(String::as_str).collect();
            runner.call_bounded(&pieces, APPLY_TIMEOUT)
        })
    });
    if applier.interrupted {
        Err(Halt::Interrupted)
    } else {
        Ok(report)
    }
}

/// The commands of one apply, one at a time: once an interrupt is seen no later command starts, and what the earlier
/// ones did stays as it is (Python's `KeyboardInterrupt` leaves `apply` the same way).
#[derive(Default)]
struct Applier {
    interrupted: bool,
}

impl Applier {
    fn one(&mut self, call: impl FnOnce() -> Result<Done, NotRun>) -> CommandResult {
        if self.interrupted {
            return CommandResult::not_run("KeyboardInterrupt", "not run");
        }
        match call() {
            Ok(done) => CommandResult::finished(Some(done.code), &done.stderr),
            Err(NotRun::Interrupted) => {
                self.interrupted = true;
                CommandResult::not_run("KeyboardInterrupt", "interrupted")
            }
            Err(NotRun::Failed(kind, message)) => CommandResult::not_run(kind, &message),
        }
    }
}

fn command_json(command: &Command) -> PyValue {
    PyValue::List(command.args().iter().map(|each| text(each)).collect())
}

/// `apply.json`: the commands applied, the rows refused and the commands that failed (and, past the limit of a run,
/// those left out).
pub(super) fn report_json(report: &Report) -> PyValue {
    let mut pairs = vec![
        (
            "applied".to_owned(),
            PyValue::List(report.applied.iter().map(command_json).collect()),
        ),
        (
            "refused".to_owned(),
            PyValue::List(
                report
                    .refused
                    .iter()
                    .map(|each| {
                        PyValue::Dict(vec![
                            ("row".to_owned(), each.row.clone()),
                            ("reason".to_owned(), text(&each.reason)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "failed".to_owned(),
            PyValue::List(
                report
                    .failed
                    .iter()
                    .map(|each| {
                        PyValue::Dict(vec![
                            ("args".to_owned(), command_json(&each.args)),
                            ("code".to_owned(), PyValue::Int(i128::from(each.code))),
                            ("stderr".to_owned(), text(&each.stderr)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ];
    if !report.left_out.is_empty() {
        pairs.push((
            "left_out".to_owned(),
            PyValue::List(report.left_out.iter().map(command_json).collect()),
        ));
    }
    PyValue::Dict(pairs)
}

#[cfg(test)]
mod tests {
    use super::{Applier, Done, NotRun};

    fn done(code: i32) -> Result<Done, NotRun> {
        Ok(Done {
            code,
            stdout: String::new(),
            stderr: "said".to_owned(),
        })
    }

    #[test]
    fn an_interrupt_between_two_calls_starts_no_later_command_and_keeps_the_applied_one() {
        let mut applier = Applier::default();
        assert_eq!(applier.one(|| done(0)).code, 0);
        assert!(!applier.interrupted);
        let cut = applier.one(|| Err(NotRun::Interrupted));
        assert_ne!(cut.code, 0);
        assert!(applier.interrupted);
        let later = applier.one(|| panic!("a command started after the interrupt"));
        assert_ne!(later.code, 0);
    }

    #[test]
    fn a_failed_call_does_not_stop_the_next_one() {
        let mut applier = Applier::default();
        assert_ne!(
            applier
                .one(|| Err(NotRun::Failed("OSError", "x".to_owned())))
                .code,
            0
        );
        assert_eq!(applier.one(|| done(0)).code, 0);
        assert!(!applier.interrupted);
    }
}
