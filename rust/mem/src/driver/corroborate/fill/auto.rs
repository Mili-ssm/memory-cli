//! The automatic fill (`fill_auto`), which `auto` calls: a writer session, the code check, a second session that
//! checks the survivors against their claims, then [`apply_fill`]. Every doubt ends in not writing. A session with no
//! usable answer is a failed session: no lesson is charged an attempt and nothing is applied.

use super::super::applier::{Applier, Setup};
use super::super::ask::{CHECK_MODEL, PROPOSE_MODEL, interrupted, missing_codex};
use super::super::ask_file::{AskJob, Asked, ask};
use super::super::briefs::{CHECK_BRIEF, FILL_BRIEF};
use super::super::journal::Journal;
use super::super::world::World;
use super::apply::{SETTLE_VARS, apply_fill};
use super::dry_run::runner_of;
use super::{Host, Tool, count, fill_run_folder, write_private};
use crate::driver::start;
use crate::driver::{Step, jobs, os};
use mem_core::config;
use mem_core::corroborate::{
    CheckItem, FILL_CAP, FillState, Item, SessionLimits, Spend, check_lines, fill_candidates,
    fill_fingerprint, fill_lines, fill_records, scope_name, screen_proposals, validate_check,
    validate_fill,
};
use mem_core::memories::{claim_digest, fill_key};
use mem_core::platform::safe_io;
use mem_core::platform::state_file::{self, StateFile};
use mem_core::py::PyError;
use mem_core::py::json::Mode;
use mem_core::py::json::value::{PyValue, parse_value_state};
use mem_core::runner::Runner;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const ATTEMPTS_NAME: &str = "fill-attempts.json";
const CHECK_REFUSAL: &str = "the checker did not find the short form faithful to the claim";
const APPLY_REFUSAL: &str = "mem refused to write the short form";
/// The characters of a reason `mem triage hold` takes.
const REASON_LIMIT: usize = 200;

/// What the run reports and saves in the status file.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub asked: usize,
    pub written: usize,
    pub dropped: usize,
    pub refused_code: usize,
    pub refused_check: usize,
    pub to_triage: usize,
    pub left: usize,
    pub cost: f64,
    pub tokens: i64,
    pub runner: &'static str,
    pub stopped: Option<String>,
}

impl Default for Report {
    fn default() -> Self {
        Self {
            asked: 0,
            written: 0,
            dropped: 0,
            refused_code: 0,
            refused_check: 0,
            to_triage: 0,
            left: 0,
            cost: 0.0,
            tokens: 0,
            runner: "claude",
            stopped: None,
        }
    }
}

impl Report {
    /// Python's dictionary of the run, in its key order.
    #[must_use]
    pub fn value(&self) -> PyValue {
        let stopped = self.stopped.clone().map_or(PyValue::Null, PyValue::Str);
        let pairs = [
            ("asked", count(self.asked)),
            ("written", count(self.written)),
            ("dropped", count(self.dropped)),
            ("refused_code", count(self.refused_code)),
            ("refused_check", count(self.refused_check)),
            ("to_triage", count(self.to_triage)),
            ("left", count(self.left)),
            ("cost", PyValue::Float(self.cost)),
            ("tokens", PyValue::Int(self.tokens.into())),
            ("runner", PyValue::Str(self.runner.to_owned())),
            ("stopped", stopped),
        ];
        PyValue::Dict(pairs.map(|(k, v)| (k.to_owned(), v)).into())
    }
}

/// One session of the run: its folder's name, its limits and what it is asked.
pub struct Call<'a> {
    pub scratch: &'a Path,
    pub name: &'a str,
    pub limits: SessionLimits<'a>,
    pub job: AskJob<'a>,
}

/// How a session is run.
pub type Sessions<'a> = dyn FnMut(Call<'_>, &mut Spend) -> Result<Asked, PyError> + 'a;

/// `fill_auto`: `claude` as `auto` was given it. The caller has pinned `--runner` in `host.process`.
///
/// # Errors
/// `KeyboardInterrupt`; a state folder, scratch folder or journal that cannot be written.
pub fn fill_auto(
    host: &Host<'_>,
    tool: &Tool,
    claude: Option<&str>,
    budget: f64,
) -> Result<Report, PyError> {
    let claude = start::claude_of(claude, host.env);
    let binary = claude.clone().unwrap_or_default();
    let mut sessions = |call: Call<'_>, spend: &mut Spend| {
        ask(
            &binary,
            call.scratch,
            call.name,
            call.limits,
            call.job,
            spend,
            host.process,
        )
    };
    fill_with(host, tool, claude.is_some(), budget, &mut sessions)
}

/// [`fill_auto`] with its sessions given.
///
/// # Errors
/// As [`fill_auto`].
pub fn fill_with(
    host: &Host<'_>,
    tool: &Tool,
    has_claude: bool,
    budget: f64,
    sessions: &mut Sessions<'_>,
) -> Result<Report, PyError> {
    let Some(lock) = jobs::take_lock(host.cdir)? else {
        return Ok(Report {
            stopped: Some("a run is going".to_owned()),
            ..Report::default()
        });
    };
    let mut run = Auto {
        host,
        tool,
        budget,
        report: Report::default(),
        spend: Spend::new(Runner::Claude),
        sessions,
    };
    let done = run.locked(has_claude);
    drop(lock);
    done
}

/// A lesson the run asks about.
struct Lesson {
    handle: String,
    claim: String,
    context: Option<String>,
    project: Option<PathBuf>,
    scope: String,
    key: String,
    digest: String,
}

/// The candidates and the attempts state.
struct Plan {
    state: FillState,
    /// In the order of the candidates.
    ids: Vec<String>,
    lessons: HashMap<String, Lesson>,
    /// What the writer reads.
    lines: String,
    global: Option<PathBuf>,
    fingerprint: String,
}

/// A short form that passed both checks, as a fill item.
struct Passed {
    id: String,
    short: String,
    topic: String,
}

/// What reached the records.
#[derive(Default)]
struct Reached {
    /// The ids written.
    applied: Vec<String>,
    /// The apply failed: what it wrote was read back from the records.
    failed: bool,
    /// Why the run stopped once the records were written.
    stopped: Option<String>,
}

/// Why each refused lesson was refused, and what passed the writer session and the code check.
struct Proposals {
    refused: Vec<(String, String)>,
    passed: Vec<Passed>,
}

/// A step that ends the run with `stopped`, or an error.
enum End {
    Stop(String),
    Failed(PyError),
}

impl From<PyError> for End {
    fn from(error: PyError) -> Self {
        Self::Failed(error)
    }
}

struct Auto<'a, 's> {
    host: &'a Host<'a>,
    tool: &'a Tool,
    budget: f64,
    report: Report,
    spend: Spend,
    sessions: &'a mut Sessions<'s>,
}

impl Auto<'_, '_> {
    /// `_finish`: the cost to 6 places, the report saved in the status file.
    fn finish(&mut self, stopped: Option<String>) -> Result<Report, PyError> {
        self.report.stopped = stopped;
        self.report.cost = format!("{:.6}", self.report.cost)
            .parse()
            .unwrap_or(self.report.cost);
        jobs::save_status(self.host.cdir, vec![("fill", self.report.value())], false)?;
        Ok(self.report.clone())
    }

    fn save(&self, state: &FillState) -> Step<()> {
        let path = self.host.cdir.join(ATTEMPTS_NAME);
        safe_io::replace_file(&path, state.dumps().as_bytes(), Some(0o600)).map_err(os(&path))
    }

    /// The candidates, or why there is nothing to read them from.
    fn plan(&self) -> Result<Plan, String> {
        let today = config::today(self.host.env);
        let unreadable = |_| "the registry is unreadable".to_owned();
        let world =
            World::read(self.host.env, self.host.sandboxed(), &today).map_err(unreadable)?;
        let path = self.host.cdir.join(ATTEMPTS_NAME);
        let state = match state_file::read(&path, parse_value_state) {
            StateFile::Missing => FillState::from_value(&PyValue::Null),
            StateFile::Value(value) => FillState::from_value(&value),
            StateFile::Unusable(why) => return Err(state_file::refusal(path.display(), &why)),
        };
        let attempts_unread =
            |e: mem_core::memories::Unsupported| format!("the attempts cannot be read: {}", e.0);
        let (found, global) = (world.project_memories(), world.global_memories());
        let candidates: Vec<Item<'_>> =
            fill_candidates(&found, &global, &today, FILL_CAP, Some(&state.attempts()))
                .map_err(attempts_unread)?;
        let mut all: HashMap<String, _> = fill_records(&found, &global)
            .into_iter()
            .map(|record| (record.id.clone(), record.project))
            .collect();
        let lessons: HashMap<String, Lesson> = candidates
            .iter()
            .map(|(id, m)| {
                let project = all.remove(id).flatten();
                let path = project.map(|p| p.path.clone());
                let lesson = Lesson {
                    handle: m.handle.clone(),
                    claim: m.claim.clone(),
                    context: m.context.clone(),
                    scope: scope_name(path.as_deref(), &world.names),
                    key: fill_key(project.map(|p| p.key.as_str()), &m.handle),
                    digest: claim_digest(&m.claim),
                    project: path,
                };
                (id.clone(), lesson)
            })
            .collect();
        let fingerprint = fill_fingerprint(
            lessons
                .values()
                .map(|l| (l.key.clone(), l.digest.clone()))
                .collect(),
        );
        Ok(Plan {
            ids: candidates.iter().map(|(id, _)| id.clone()).collect(),
            lines: fill_lines(&candidates),
            state,
            lessons,
            global: world.global.clone(),
            fingerprint,
        })
    }

    /// The run's runner; why the run cannot start.
    fn resolve_runner(&mut self, has_claude: bool) -> Option<&'static str> {
        let Ok(runner) = runner_of(self.host) else {
            return Some("the runner setting is invalid");
        };
        self.spend.runner = runner;
        if runner == Runner::Claude {
            self.report.runner = "claude";
            return (!has_claude).then_some("no claude binary");
        }
        self.report.runner = "codex";
        missing_codex(&self.spend, self.host.process).map(|_| "no codex binary")
    }

    fn locked(&mut self, has_claude: bool) -> Result<Report, PyError> {
        // before any session: the run could not record what it spent
        if let Err(why) = jobs::read_status(self.host.cdir) {
            self.report.stopped = Some(why);
            return Ok(self.report.clone());
        }
        let mut plan = match self.plan() {
            Ok(plan) => plan,
            Err(why) => return self.finish(Some(why)),
        };
        self.report.asked = plan.ids.len();
        if plan.ids.is_empty() {
            return self.finish(None);
        }
        if plan.state.waits(&plan.fingerprint) {
            self.report.asked = 0;
            return self.finish(Some("waiting for the lessons to change".to_owned()));
        }
        if let Some(why) = self.resolve_runner(has_claude) {
            return self.finish(Some(why.to_owned()));
        }
        match self.sessions(&plan) {
            Ok(proposals) => self.settle(&mut plan, proposals),
            Err(End::Stop(why)) => {
                plan.state.failed(&plan.fingerprint);
                self.save(&plan.state)?;
                self.finish(Some(why))
            }
            Err(End::Failed(error)) => Err(error),
        }
    }

    fn session(
        &mut self,
        scratch: &Path,
        name: &str,
        model: &str,
        job: AskJob<'_>,
    ) -> Result<Asked, PyError> {
        let call = Call {
            scratch,
            name,
            limits: SessionLimits {
                model,
                max_budget: self.budget,
            },
            job,
        };
        let asked = (self.sessions)(call, &mut self.spend)?;
        interrupted()?;
        self.report.cost += asked.cost;
        self.report.tokens = self.spend.tokens;
        Ok(asked)
    }

    /// The writer session and the code check, then the checker session on what passed.
    fn sessions(&mut self, plan: &Plan) -> Result<Proposals, End> {
        let temp = tempfile::Builder::new()
            .prefix("mem-corroborate-fill-")
            .tempdir()
            .map_err(os(Path::new("mem-corroborate-fill-")))?;
        let scratch = temp.path();
        let settings = scratch.join("settings.json");
        write_private(&settings, br#"{"disableAllHooks": true}"#).map_err(os(&settings))?;
        let mut proposals = self.write_session(plan, scratch)?;
        if !proposals.passed.is_empty() {
            self.check_session(plan, scratch, &mut proposals)?;
        }
        Ok(proposals)
    }

    fn write_session(&mut self, plan: &Plan, scratch: &Path) -> Result<Proposals, End> {
        let job = AskJob {
            template: FILL_BRIEF,
            text: &plan.lines,
            text_key: "lessons",
            out_name: "fill.json",
        };
        let asked = self.session(scratch, "write", PROPOSE_MODEL, job)?;
        let answer = asked
            .payload
            .filter(|payload| asked.ok && matches!(payload.get("items"), Some(PyValue::List(_))));
        let Some(answer) = answer else {
            return Err(End::Stop(format!(
                "the writer session gave no usable answer{}",
                asked.why
            )));
        };
        let ids: Vec<&str> = plan.ids.iter().map(String::as_str).collect();
        let (kept, _) = validate_fill(&answer, &ids);
        let claims: Vec<(&str, &str)> = ids
            .iter()
            .filter_map(|id| Some((*id, plan.lessons.get(*id)?.claim.as_str())))
            .collect();
        let (refused, passed) = screen_proposals(&claims, &kept);
        // every refusal before the checker, a missing proposal included
        self.report.refused_code = refused.len();
        let passed = passed
            .into_iter()
            .map(|one| Passed {
                id: one.id,
                short: one.short,
                topic: one.topic,
            })
            .collect();
        Ok(Proposals { refused, passed })
    }

    fn check_session(
        &mut self,
        plan: &Plan,
        scratch: &Path,
        proposals: &mut Proposals,
    ) -> Result<(), End> {
        let items: Vec<CheckItem<'_>> = proposals
            .passed
            .iter()
            .filter_map(|item| {
                let lesson = plan.lessons.get(&item.id)?;
                Some(CheckItem {
                    id: &item.id,
                    claim: &lesson.claim,
                    context: lesson.context.as_deref(),
                    short: &item.short,
                })
            })
            .collect();
        let text = check_lines(&items);
        let job = AskJob {
            template: CHECK_BRIEF,
            text: &text,
            text_key: "pairs",
            out_name: "verdicts.json",
        };
        let asked = self.session(scratch, "check", CHECK_MODEL, job)?;
        let ids: Vec<&str> = proposals.passed.iter().map(|i| i.id.as_str()).collect();
        let checked = asked
            .payload
            .as_ref()
            .filter(|_| asked.ok)
            .and_then(|payload| validate_check(payload, &ids));
        let Some(faithful) = checked else {
            return Err(End::Stop(format!(
                "the checker session gave no usable answer{}",
                asked.why
            )));
        };
        let (passed, refused): (Vec<_>, Vec<_>) = std::mem::take(&mut proposals.passed)
            .into_iter()
            .partition(|item| faithful.get(&item.id) == Some(&true));
        self.report.refused_check = refused.len();
        proposals.passed = passed;
        proposals.refused.extend(
            refused
                .into_iter()
                .map(|i| (i.id, CHECK_REFUSAL.to_owned())),
        );
        Ok(())
    }

    /// Applies what passed, charges the attempts and sends the lessons that used their last one to triage.
    fn settle(&mut self, plan: &mut Plan, mut proposals: Proposals) -> Result<Report, PyError> {
        let reached = self.apply(plan, &mut proposals)?;
        let used_up = match charge(plan, &reached.applied, &proposals.refused) {
            Ok(used_up) => used_up,
            Err(why) => return self.finish(Some(why)),
        };
        if reached.failed {
            plan.state.failed(&plan.fingerprint);
        } else {
            plan.state.succeeded();
        }
        self.save(&plan.state)?;
        for (id, why) in used_up {
            let Some(lesson) = plan.lessons.get(&id) else {
                continue;
            };
            if lesson.project.is_none() && self.hold(&lesson.handle, &why, plan.global.as_deref()) {
                self.report.to_triage += 1;
            } else {
                self.report.left += 1;
            }
        }
        self.finish(reached.stopped)
    }

    /// Writes what passed. After a failed apply, what reached the records is read back from them.
    fn apply(&mut self, plan: &Plan, proposals: &mut Proposals) -> Result<Reached, PyError> {
        let items: Vec<PyValue> = proposals
            .passed
            .iter()
            .filter_map(|item| Some(item_value(item, plan.lessons.get(&item.id)?)))
            .collect();
        if items.is_empty() {
            return Ok(Reached::default());
        }
        let run = fill_run_folder(self.host.cdir)?;
        let done = apply_fill(self.host, self.tool, &items, &run, false);
        match done {
            Ok(done) => {
                proposals.refused.extend(
                    done.refused
                        .into_iter()
                        .map(|id| (id, APPLY_REFUSAL.to_owned())),
                );
                self.report.written = done.written;
                self.report.dropped = done.dropped;
                self.report.left = done.failed;
                let stopped = record_applied(plan, &run, &done.applied)
                    .err()
                    .map(|error| {
                        let why = format!("applied.json could not be written: {}", error.message);
                        log_to(&run, &why);
                        why
                    });
                Ok(Reached {
                    applied: done.applied,
                    failed: false,
                    stopped,
                })
            }
            Err(error) if error.name == "KeyboardInterrupt" => Err(error),
            Err(error) => {
                log_to(
                    &run,
                    &format!("the apply failed: {}: {}", error.name, error.message),
                );
                let applied = self.written_ids(&proposals.passed);
                proposals.refused.extend(
                    proposals
                        .passed
                        .iter()
                        .filter(|item| !applied.contains(&item.id))
                        .map(|item| (item.id.clone(), APPLY_REFUSAL.to_owned())),
                );
                Ok(Reached {
                    applied,
                    failed: true,
                    stopped: Some("the apply failed".to_owned()),
                })
            }
        }
    }

    /// `_written_ids`: the items whose short form is in the records now.
    fn written_ids(&self, items: &[Passed]) -> Vec<String> {
        let today = config::today(self.host.env);
        let Ok(world) = World::read(self.host.env, self.host.sandboxed(), &today) else {
            return Vec::new();
        };
        let (found, global) = (world.project_memories(), world.global_memories());
        let records = fill_records(&found, &global);
        items
            .iter()
            .filter(|item| {
                records.iter().any(|r| {
                    r.id == item.id
                        && r.memory.short.as_deref() == Some(item.short.as_str())
                        && r.memory.short_by == Some("model")
                })
            })
            .map(|item| item.id.clone())
            .collect()
    }

    fn hold(&self, handle: &str, why: &str, global: Option<&Path>) -> bool {
        let log = |_: &str| {};
        let applier = Applier::new(Setup {
            journal: Journal::new(self.host.cdir),
            lessons: &[],
            global,
            cwd: self.host.cdir,
            mem: &self.tool.mem,
            env: &self.tool.env,
            log: &log,
        });
        let target = format!("m:{handle}");
        let because: String = why.chars().take(REASON_LIMIT).collect();
        applier
            .mem(
                &["triage", "hold", &target, "--because", &because],
                None,
                None,
                &SETTLE_VARS,
            )
            .is_some_and(|done| done.code == 0)
    }
}

/// A line in the run's log; one that cannot be written is let go, the status keeps the reason.
fn log_to(run: &Path, text: &str) {
    let _ = jobs::append_log(run, text);
}

/// `applied.json`: the handles of the lessons written.
fn record_applied(plan: &Plan, run: &Path, applied: &[String]) -> Step<()> {
    let handles = applied
        .iter()
        .filter_map(|id| plan.lessons.get(id))
        .map(|l| PyValue::Str(l.handle.clone()))
        .collect();
    let path = run.join("applied.json");
    write_private(&path, PyValue::List(handles).dumps(Mode::Ascii).as_bytes()).map_err(os(&path))
}

/// The fill item of a short form that passed; it names no `load`.
fn item_value(item: &Passed, lesson: &Lesson) -> PyValue {
    let text = |value: &str| PyValue::Str(value.to_owned());
    let pairs = [
        ("id", text(&item.id)),
        ("handle", text(&lesson.handle)),
        ("scope", text(&lesson.scope)),
        ("claim", text(&lesson.claim)),
        ("short", text(&item.short)),
        ("topic", text(&item.topic)),
        ("claim_digest", text(&lesson.digest)),
    ];
    PyValue::Dict(pairs.map(|(k, v)| (k.to_owned(), v)).into())
}

/// Charges an attempt to every refused lesson; `(id, why)` of those that used the last one.
fn charge(
    plan: &mut Plan,
    applied: &[String],
    refused: &[(String, String)],
) -> Result<Vec<(String, String)>, String> {
    for id in applied {
        if let Some(lesson) = plan.lessons.get(id) {
            plan.state.spend(&lesson.key, &lesson.digest);
        }
    }
    let mut used_up = Vec::new();
    for (id, why) in refused {
        let Some(lesson) = plan.lessons.get(id) else {
            continue;
        };
        if plan
            .state
            .charge(&lesson.key, &lesson.digest)
            .map_err(|e| format!("the attempts cannot be read: {}", e.0))?
        {
            used_up.push((id.clone(), why.clone()));
        }
    }
    Ok(used_up)
}
