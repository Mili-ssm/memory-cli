//! `reword_auto`: a writer session, the code check, a second session that checks the survivors against their claims,
//! then one `mem memory edit --reworded` each. Every doubt ends in not writing; a session with no usable answer is a
//! failed session that charges no lesson. Without `apply` it writes no record and saves no state (the sessions still
//! run, and cost).

use super::super::ask::{CHECK_MODEL, PROPOSE_MODEL, interrupted};
use super::super::ask_file::{AskJob, Asked, ask};
use super::super::briefs::{CHECK_BRIEF, REWORD_BRIEF};
use super::super::fill::auto::{Call, Sessions};
use super::super::fill::runner_for;
use super::super::journal::write_private;
use super::super::world::World;
use super::edit::{Edit, Editor};
use super::{Host, Tool};
use crate::driver::{Step, jobs, os};
use mem_core::config;
use mem_core::corroborate::{
    CheckItem, FILL_FAILURES, Item, ProjectMemories, Proposal, RewordState, SessionLimits,
    SheetRow, Spend, check_lines, check_reasons, fill_records, reword_blocks, reword_candidates,
    reword_fingerprint, reword_give_ups, reword_outcome, reword_sheet, reword_state_after,
    reword_still_open, reword_survivors, validate_check, validate_reword,
};
use mem_core::files::{resolve, store_hash};
use mem_core::memories::Memory;
use mem_core::platform::state_file::{self, StateFile};
use mem_core::platform::{interrupt, safe_io};
use mem_core::py::PyError;
use mem_core::py::json::value::{PyValue, parse_value};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

const ATTEMPTS_NAME: &str = "reword-attempts.json";

/// The options of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Take the lessons that did not get worse too, at most `limit` of them.
    pub every: bool,
    pub apply: bool,
    pub sheet: Option<PathBuf>,
    pub limit: i64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            every: false,
            apply: true,
            sheet: None,
            limit: 30,
        }
    }
}

/// What the run reports.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub asked: usize,
    pub written: usize,
    pub refused_code: usize,
    pub refused_check: usize,
    pub same_text: usize,
    pub no_proposal: usize,
    pub gave_up: usize,
    pub changed: usize,
    pub failed_edits: usize,
    pub cost: f64,
    pub stopped: Option<String>,
}

impl Report {
    /// Python's dictionary of the run, in its key order.
    #[must_use]
    pub fn value(&self) -> PyValue {
        let count = |n: usize| PyValue::Int(i128::try_from(n).unwrap_or(i128::MAX));
        let stopped = self.stopped.clone().map_or(PyValue::Null, PyValue::Str);
        let pairs = [
            ("asked", count(self.asked)),
            ("written", count(self.written)),
            ("refused_code", count(self.refused_code)),
            ("refused_check", count(self.refused_check)),
            ("same_text", count(self.same_text)),
            ("no_proposal", count(self.no_proposal)),
            ("gave_up", count(self.gave_up)),
            ("changed", count(self.changed)),
            ("failed_edits", count(self.failed_edits)),
            ("cost", PyValue::Float(self.cost)),
            ("stopped", stopped),
        ];
        PyValue::Dict(pairs.map(|(k, v)| (k.to_owned(), v)).into())
    }
}

/// `reword_auto`: `claude` as `auto` was given it, resolved. The caller has pinned `--runner` in `host.process`.
/// A failure is a report with `stopped` set.
///
/// # Errors
/// `KeyboardInterrupt` only.
pub fn reword_auto(
    host: &Host<'_>,
    tool: &Tool,
    claude: Option<&str>,
    budget: f64,
    options: &Options,
) -> Result<Report, PyError> {
    let binary = claude.unwrap_or_default();
    let mut sessions = |call: Call<'_>, spend: &mut Spend| {
        ask(
            binary,
            call.scratch,
            call.name,
            call.limits,
            call.job,
            spend,
            host.process,
        )
    };
    let has_claude = !binary.is_empty();
    reword_with(host, tool, has_claude, budget, options, &mut sessions)
}

/// [`reword_auto`] with its sessions given.
///
/// # Errors
/// As [`reword_auto`].
pub fn reword_with(
    host: &Host<'_>,
    tool: &Tool,
    has_claude: bool,
    budget: f64,
    options: &Options,
    sessions: &mut Sessions<'_>,
) -> Result<Report, PyError> {
    let mut run = Run {
        host,
        tool,
        budget,
        options,
        has_claude,
        report: Report::default(),
        sessions,
    };
    if let Err(error) = run.guarded() {
        if interrupt::requested().is_some() || error.name == "KeyboardInterrupt" {
            return Err(error);
        }
        run.report.stopped = Some(format!("the step failed: {}", error.text()));
    }
    let mut report = run.report;
    report.cost = format!("{:.6}", report.cost).parse().unwrap_or(report.cost);
    Ok(report)
}

/// The state file, or why the pass may not run on it: it is there and cannot be used, so nothing may replace it.
fn read_state(path: &Path) -> Result<RewordState, String> {
    match state_file::read(path, parse_value) {
        StateFile::Missing => Ok(RewordState::read(None)),
        StateFile::Value(value) => Ok(RewordState::read(Some(&value))),
        StateFile::Unusable(why) => Err(state_file::refusal(path.display(), &why)),
    }
}

/// The candidates of a run and what it knows of them.
struct Asking<'a> {
    world: &'a World,
    items: Vec<Item<'a>>,
    /// The project folder and key of each id.
    projects: HashMap<String, (PathBuf, String)>,
    fingerprint: String,
}

impl Asking<'_> {
    fn folder(&self, id: &str) -> Option<&Path> {
        self.projects.get(id).map(|(path, _)| path.as_path())
    }
}

fn asking<'a>(
    world: &'a World,
    found: &[ProjectMemories],
    global: &[Memory],
    items: Vec<Item<'a>>,
) -> Asking<'a> {
    let projects: HashMap<String, (PathBuf, String)> = fill_records(found, global)
        .into_iter()
        .filter_map(|record| {
            let project = record.project?;
            Some((record.id, (project.path.clone(), project.key.clone())))
        })
        .collect();
    let keys: HashMap<&str, Option<&str>> = projects
        .iter()
        .map(|(id, (_, key))| (id.as_str(), Some(key.as_str())))
        .collect();
    let fingerprint = reword_fingerprint(&items, &keys);
    Asking {
        world,
        items,
        projects,
        fingerprint,
    }
}

/// What the two sessions gave.
#[derive(Default)]
struct Answers {
    proposed: Vec<Proposal>,
    accepted: Vec<String>,
    reasons: HashMap<String, String>,
}

/// Why a session gave no usable answer, or an error.
enum End {
    Stop(String),
    Failed(PyError),
}

impl From<PyError> for End {
    fn from(error: PyError) -> Self {
        Self::Failed(error)
    }
}

struct Run<'a, 's> {
    host: &'a Host<'a>,
    tool: &'a Tool,
    budget: f64,
    options: &'a Options,
    has_claude: bool,
    report: Report,
    sessions: &'a mut Sessions<'s>,
}

impl Run<'_, '_> {
    fn stop(&mut self, why: &str) {
        self.report.stopped = Some(why.to_owned());
    }

    fn save(&self, state: &RewordState) -> Step<()> {
        if !self.options.apply {
            return Ok(());
        }
        let path = self.host.cdir.join(ATTEMPTS_NAME);
        safe_io::replace_file(&path, state.dumps().as_bytes(), Some(0o600)).map_err(os(&path))
    }

    fn guarded(&mut self) -> Step<()> {
        let Some(lock) = jobs::take_lock(self.host.cdir)? else {
            self.stop("a run is going");
            return Ok(());
        };
        // no paid run while the folder's status file cannot be used
        let done = match jobs::read_status(self.host.cdir) {
            Ok(_) => self.locked(),
            Err(why) => {
                self.stop(&why);
                Ok(())
            }
        };
        drop(lock);
        done
    }

    fn locked(&mut self) -> Step<()> {
        let today = config::today(self.host.env);
        let sandboxed = self.host.sandboxed();
        let Ok(world) = World::read(self.host.env, sandboxed, &today) else {
            self.stop("the registry is unreadable");
            return Ok(());
        };
        let mut state = match read_state(&self.host.cdir.join(ATTEMPTS_NAME)) {
            Ok(state) => state,
            Err(why) => {
                self.stop(&why);
                return Ok(());
            }
        };
        if self.options.apply {
            self.retry_give_ups(&world, &state)?;
        }
        let (found, global) = (world.project_memories(), world.global_memories());
        let entries = state.entries();
        let every = self.options.every;
        let mut items = reword_candidates(&found, &global, &today, &entries, every);
        if every {
            items.truncate(usize::try_from(self.options.limit).unwrap_or(0));
        }
        self.report.asked = items.len();
        if items.is_empty() {
            return Ok(());
        }
        let asking = asking(&world, &found, &global, items);
        self.pass(&asking, &mut state)
    }

    /// The `--reword-failed` edit of a give-up that did not run.
    fn retry_give_ups(&mut self, world: &World, state: &RewordState) -> Step<()> {
        let (found, global) = (world.project_memories(), world.global_memories());
        let mut editor = Editor::new(self.host, self.tool, world.global.as_deref());
        for record in reword_give_ups(&found, &global, state) {
            let project = record.project.map(|p| p.path.as_path());
            if editor.edit(project, record.memory, &["--reword-failed"])? == Edit::Written {
                self.report.gave_up += 1;
            }
        }
        Ok(())
    }

    fn pass(&mut self, asking: &Asking<'_>, state: &mut RewordState) -> Step<()> {
        state.start(&asking.fingerprint);
        let mut spend = Spend::new(runner_for(self.host)?);
        if state.failures >= FILL_FAILURES {
            self.report.asked = 0;
            self.stop("waiting for the lessons to change");
            return Ok(());
        }
        if !self.has_claude {
            self.stop("no claude binary");
            return Ok(());
        }
        let answers = match self.sessions(asking, &mut spend) {
            Ok(answers) => answers,
            Err(End::Stop(why)) => {
                state.failed(&asking.fingerprint);
                self.save(state)?;
                self.stop(&why);
                return Ok(());
            }
            Err(End::Failed(error)) => return Err(error),
        };
        let accepted: Vec<&str> = answers.accepted.iter().map(String::as_str).collect();
        let mut outcome = reword_outcome(&asking.items, &answers.proposed, &accepted);
        if self.options.apply {
            self.apply(asking, state, &answers.proposed, &mut outcome)?;
        }
        self.tally(&outcome);
        if let Some(sheet) = &self.options.sheet {
            // the run is done, so a sheet that cannot be written does not turn it into a failed step
            if self.write_sheet(sheet, asking, &answers, &outcome).is_err() {
                self.stop("the sheet could not be written");
                return Ok(());
            }
        }
        Ok(())
    }

    fn session(
        &mut self,
        spend: &mut Spend,
        scratch: &Path,
        name: &str,
        model: &str,
        job: AskJob<'_>,
    ) -> Step<Asked> {
        let call = Call {
            scratch,
            name,
            limits: SessionLimits {
                model,
                max_budget: self.budget,
            },
            job,
        };
        let asked = (self.sessions)(call, spend)?;
        interrupted()?;
        self.report.cost += asked.cost;
        Ok(asked)
    }

    /// The writer session and the code check, then the checker session on what passed.
    fn sessions(&mut self, asking: &Asking<'_>, spend: &mut Spend) -> Result<Answers, End> {
        let temp = tempfile::Builder::new()
            .prefix("mem-corroborate-reword-")
            .tempdir()
            .map_err(os(Path::new("mem-corroborate-reword-")))?;
        let scratch = temp.path();
        let settings = scratch.join("settings.json");
        write_private(&settings, br#"{"disableAllHooks": true}"#).map_err(os(&settings))?;
        let proposed = self.write_session(asking, scratch, spend)?;
        let (kept, _) = reword_survivors(&proposed, &asking.items);
        if kept.is_empty() {
            return Ok(Answers {
                proposed,
                ..Answers::default()
            });
        }
        let pairs: Vec<CheckItem<'_>> = kept
            .iter()
            .map(|(id, m, short)| CheckItem {
                id,
                claim: &m.claim,
                context: m.context.as_deref(),
                short,
            })
            .collect();
        let text = check_lines(&pairs);
        let job = AskJob {
            template: CHECK_BRIEF,
            text: &text,
            text_key: "pairs",
            out_name: "reword-check.json",
        };
        let asked = self.session(spend, scratch, "check", CHECK_MODEL, job)?;
        let ids: Vec<&str> = kept.iter().map(|(id, ..)| id.as_str()).collect();
        let answer = asked.payload.as_ref().filter(|_| asked.ok);
        let checked = answer.and_then(|payload| Some((payload, validate_check(payload, &ids)?)));
        let Some((payload, faithful)) = checked else {
            return Err(End::Stop(format!(
                "the checker session gave no usable answer{}",
                asked.why
            )));
        };
        let reasons = check_reasons(payload);
        let accepted = faithful
            .into_iter()
            .filter_map(|(id, faithful)| faithful.then_some(id))
            .collect();
        Ok(Answers {
            proposed,
            accepted,
            reasons,
        })
    }

    fn write_session(
        &mut self,
        asking: &Asking<'_>,
        scratch: &Path,
        spend: &mut Spend,
    ) -> Result<Vec<Proposal>, End> {
        let text = reword_blocks(&asking.items);
        let job = AskJob {
            template: REWORD_BRIEF,
            text: &text,
            text_key: "lessons",
            out_name: "reword.json",
        };
        let asked = self.session(spend, scratch, "write", PROPOSE_MODEL, job)?;
        let answer = asked.payload.as_ref().filter(|_| asked.ok);
        answer
            .and_then(|payload| validate_reword(payload, &asking.items).ok())
            .ok_or_else(|| {
                End::Stop(format!(
                    "the writer session gave no usable answer{}",
                    asked.why
                ))
            })
    }

    /// The edits of the accepted wordings, the state, then the marks of the lessons given up on.
    fn apply(
        &mut self,
        asking: &Asking<'_>,
        state: &mut RewordState,
        proposed: &[Proposal],
        outcome: &mut [(String, &'static str)],
    ) -> Step<()> {
        let mut editor = Editor::new(self.host, self.tool, asking.world.global.as_deref());
        for ((id, m), (_, word)) in asking.items.iter().zip(outcome.iter_mut()) {
            if *word != "written" {
                continue;
            }
            let Some(short) = proposed.iter().find(|p| p.id == *id).map(|p| &p.short) else {
                continue;
            };
            // the record as it is at the moment of the edit: the owner may have changed it since it was read
            let (found, global) = (
                asking.world.project_memories(),
                asking.world.global_memories(),
            );
            let now = fill_records(&found, &global)
                .into_iter()
                .find(|record| record.id == *id)
                .map(|record| record.memory);
            if !reword_still_open(now, m) {
                *word = "changed";
                continue;
            }
            let short = format!("--short={short}");
            match editor.edit(asking.folder(id), m, &[&short, "--reworded"])? {
                Edit::Written => {}
                Edit::Refused => *word = "refused_code",
                Edit::Failed => *word = "failed_edit",
            }
        }
        let known: HashMap<&str, Option<&Path>> = asking
            .items
            .iter()
            .map(|(id, _)| (id.as_str(), asking.folder(id)))
            .collect();
        let (next, give_up) =
            reword_state_after(&state.entries(), &asking.items, outcome, &known, |folder| {
                store_hash(&resolve(folder).to_string_lossy())
            });
        if let Some(lessons) = next.get("lessons") {
            state.lessons = lessons.clone();
        }
        // as a failed session: repeated failures end in the wait
        if outcome.iter().any(|(_, word)| *word == "failed_edit") {
            state.failed(&asking.fingerprint);
        } else {
            state.succeeded();
        }
        self.save(state)?;
        for (id, m) in asking.items.iter().filter(|(id, _)| give_up.contains(id)) {
            if editor.edit(asking.folder(id), m, &["--reword-failed"])? == Edit::Written {
                self.report.gave_up += 1;
            }
        }
        Ok(())
    }

    fn tally(&mut self, outcome: &[(String, &str)]) {
        let of = |wanted: &str| outcome.iter().filter(|(_, word)| *word == wanted).count();
        self.report.refused_code = of("refused_code");
        self.report.refused_check = of("refused_check");
        self.report.same_text = of("same_text");
        self.report.no_proposal = of("no_proposal");
        self.report.changed = of("changed");
        self.report.failed_edits = of("failed_edit");
        self.report.written = if self.options.apply { of("written") } else { 0 };
    }

    fn write_sheet(
        &self,
        sheet: &Path,
        asking: &Asking<'_>,
        answers: &Answers,
        outcome: &[(String, &str)],
    ) -> io::Result<()> {
        let rows: Vec<SheetRow<'_>> = asking
            .items
            .iter()
            .zip(outcome)
            .map(|((id, m), (_, word))| {
                let proposed = answers.proposed.iter().find(|p| p.id == *id);
                let word = if *word == "written" && !self.options.apply {
                    "would be written"
                } else {
                    word
                };
                [
                    Some(id.as_str()),
                    Some(m.claim.as_str()),
                    m.short.as_deref(),
                    proposed.map(|p| p.short.as_str()),
                    Some(word),
                    answers.reasons.get(id).map(String::as_str),
                ]
            })
            .collect();
        write_private(sheet, reword_sheet(&rows).as_bytes())
    }
}
