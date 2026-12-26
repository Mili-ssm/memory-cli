//! Steps 4 and 5, the verdicts (`verdict_input`, `verdict_step`, `apply`): a Haiku session that reads the evidence and
//! writes its verdicts, and the marks and findings those verdicts allow, run as `mem` calls. The session reads and
//! writes inside its own folder only. Nothing it says is applied unless `mem_core::research` accepts the row.

use super::memory::file_cmd;
use super::run::{Context, Run};
use super::text::render;
use crate::driver::INTERRUPT_NAME;
use crate::driver::Stop;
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
use std::time::{Duration, Instant};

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
    fs::write(path, content)
        .map_err(os(path))
        .map_err(Stop::from)
}

/// `verdict_step`: the verdicts the session wrote, as a JSON object.
pub(super) fn step(run: &mut Run, ctx: &Context, data: &PyValue) -> Step<PyValue> {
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
    run.session("verdict", &cmd, (&folder, &work), &ctx.session_env, &prompt)?;
    let read = fs::read(&wanted)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|text| parse_value(&text).ok().flatten());
    match read {
        None => Err(Stop::Refused(
            "the verdict session wrote no valid verdicts.json".to_owned(),
        )),
        Some(verdicts @ PyValue::Dict(_)) => Ok(verdicts),
        Some(_) => Err(Stop::Refused(
            "verdicts.json is not a JSON object".to_owned(),
        )),
    }
}

/// What applying the verdicts came to.
pub(super) struct Applied {
    pub report: Report,
    /// Planned commands that never started: the run's time was over, or an interrupt came first. They are in no list
    /// of `report`, and `apply.json` and the run's report show them as left out.
    pub unrun: Vec<Command>,
    pub interrupted: bool,
}

/// The apply: each command runs with at most [`APPLY_TIMEOUT`], and none starts once `until` has passed.
pub(super) fn apply(
    ctx: &Context,
    verdicts: &PyValue,
    checked: &Checked,
    web: &WebInput,
    until: Instant,
) -> Applied {
    let plan = plan_commands(verdicts, checked, web);
    let runner = ctx.mem();
    let root = ctx.store.to_string_lossy().into_owned();
    let mut applier = Applier::default();
    let mut report = plan.run(|command: &Command| {
        applier.one(until, |timeout| {
            let argv = mem_argv(&[], Some(&root), command);
            let pieces: Vec<&str> = argv.iter().map(String::as_str).collect();
            runner.call_bounded(&pieces, timeout)
        })
    });
    // A command that did not start is a failure to `Plan::run`; once one is skipped every later one is, so they are
    // the last entries of `failed`.
    let first = report.failed.len() - applier.unrun;
    let unrun = report
        .failed
        .split_off(first)
        .into_iter()
        .map(|each| each.args)
        .collect();
    Applied {
        report,
        unrun,
        interrupted: applier.interrupted,
    }
}

/// The commands of one apply, one at a time: once an interrupt is seen or the run's time is over no later command
/// starts, and what the earlier ones did stays as it is (Python's `KeyboardInterrupt` leaves `apply` the same way).
#[derive(Default)]
struct Applier {
    interrupted: bool,
    /// How many commands were asked for and did not start.
    unrun: usize,
}

impl Applier {
    /// `call` gets the time it may take: `min(`[`APPLY_TIMEOUT`]`, time left of the run)`. A command that did not
    /// start answers like a failure (which `Plan::run` files) and is counted in `unrun` for the caller to take back.
    fn one(
        &mut self,
        until: Instant,
        call: impl FnOnce(Duration) -> Result<Done, NotRun>,
    ) -> CommandResult {
        let left = until.saturating_duration_since(Instant::now());
        if self.interrupted || left.is_zero() {
            self.unrun += 1;
            return CommandResult::not_run("NotRun", "not started");
        }
        match call(left.min(APPLY_TIMEOUT)) {
            Ok(done) => CommandResult::finished(Some(done.code), &done.stderr),
            Err(NotRun::Interrupted) => {
                self.interrupted = true;
                CommandResult::not_run(INTERRUPT_NAME, "interrupted")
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
pub(super) fn report_json(report: &Report, unrun: &[Command]) -> PyValue {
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
    if !report.left_out.is_empty() || !unrun.is_empty() {
        pairs.push((
            "left_out".to_owned(),
            PyValue::List(
                report
                    .left_out
                    .iter()
                    .chain(unrun)
                    .map(command_json)
                    .collect(),
            ),
        ));
    }
    PyValue::Dict(pairs)
}

#[cfg(test)]
mod tests {
    use super::{APPLY_TIMEOUT, Applier, Done, Duration, Instant, NotRun};

    fn done(code: i32) -> Done {
        Done {
            code,
            stdout: String::new(),
            stderr: "said".to_owned(),
        }
    }

    fn far() -> Instant {
        Instant::now() + Duration::from_secs(3600)
    }

    #[test]
    fn an_interrupt_between_two_calls_starts_no_later_command_and_keeps_the_applied_one() {
        let mut applier = Applier::default();
        assert_eq!(applier.one(far(), |_| Ok(done(0))).code, 0);
        assert!(!applier.interrupted);
        let cut = applier.one(far(), |_| Err(NotRun::Interrupted));
        assert_ne!(cut.code, 0);
        assert!(applier.interrupted);
        let later = applier.one(far(), |_| panic!("a command started after the interrupt"));
        assert_ne!(later.code, 0);
        assert_eq!(applier.unrun, 1);
    }

    #[test]
    fn a_failed_call_does_not_stop_the_next_one() {
        let mut applier = Applier::default();
        assert_ne!(
            applier
                .one(far(), |_| Err(NotRun::Failed("OSError", "x".to_owned())))
                .code,
            0
        );
        assert_eq!(applier.one(far(), |_| Ok(done(0))).code, 0);
        assert!(!applier.interrupted);
        assert_eq!(applier.unrun, 0);
    }

    #[test]
    fn no_command_starts_past_the_deadline_and_each_one_gets_the_time_left_at_most() {
        let mut applier = Applier::default();
        let mut given = None;
        applier.one(far(), |timeout| {
            given = Some(timeout);
            Ok(done(0))
        });
        assert_eq!(given, Some(APPLY_TIMEOUT));
        applier.one(Instant::now() + Duration::from_secs(5), |timeout| {
            given = Some(timeout);
            Ok(done(0))
        });
        assert!(given.is_some_and(|got| got <= Duration::from_secs(5) && !got.is_zero()));
        let late = applier.one(Instant::now(), |_| panic!("started past the deadline"));
        assert_ne!(late.code, 0);
        assert_eq!(applier.unrun, 1);
        assert!(!applier.interrupted);
    }
}
