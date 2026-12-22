//! `mem-integrate run` (`cmd_run` and what it calls): the run lock, the run folder, `reconcile`, the candidates, and
//! per synthesis a place session, a check session and one `mem synthesis integrate` for the rows both agree on.
//!
//! The order of the writes is the safety of this program and is Python's: the intent file, `mem synthesis
//! integrate`, the group in the record, the notes marked done, the intent deleted. A crash between two steps leaves
//! what `reconcile` settles at the next run.
//!
//! An interrupt is no failure of the run: as with Python's `KeyboardInterrupt`, which `except Exception` does not
//! catch, nothing after the interrupted step starts, the record and the intent stay as they are, the closing
//! `mem history commit` still runs (Python's `finally`), the lock is released and the exit code is 128 plus the
//! signal. The entry installs the handlers; the self-check does not.

use super::reconcile::{Job, reconcile};
use super::{Child, NAME, Places, cli};
use crate::driver::env::{self, Package};
use crate::driver::jobs::{self, new_group, truncate_failure};
use crate::driver::mem_child::{Mem, history_commit, history_commit_finishing};
use crate::driver::session::{
    self, EPSILON, MAX_INPUT_BYTES, SESSION_TIMEOUT, answer_line, python_bool, session_spec,
};
use crate::driver::{Step, os};
use mem_core::config::Env;
use mem_core::headless::{self, NO_COST};
use mem_core::integrate::answers::answer_lines;
use mem_core::integrate::plan::{
    Candidate, agreed, candidates_of, ignored_lines, offered_of, place_input, placement_rows,
    row_line,
};
use mem_core::integrate::state::{
    GroupRecord, Intent, RunRecord, delete_intent, mark_done, read_done, write_intent, write_record,
};
use mem_core::notes::{Action, Row};
use mem_core::platform::{files, interrupt, locks, text_mode};
use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::py::json::value::{PyValue, parse_value};
use mem_core::py::{self, PyError};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

const COLUMNS: [&str; 7] = [
    "synthesis",
    "notes",
    "placed",
    "checked",
    "applied",
    "refused",
    "cost",
];
const UNREADABLE_FAILURE: &str = "the session could not read its input file";
/// `UNREADABLE`, lower case: the text is matched without regard to case.
const UNREADABLE: [&str; 4] = [
    "permission denied",
    "cannot read",
    "could not read",
    "no such file",
];
/// The briefs of `memory_cli/integrate/briefs`, embedded for an install with no Python package beside this binary.
const PLACE_BRIEF: &str = include_str!("../../../../../memory_cli/integrate/briefs/place-brief.md");
const CHECK_BRIEF: &str = include_str!("../../../../../memory_cli/integrate/briefs/check-brief.md");
const BRIEFS_PATH: &str = "memory_cli/integrate/briefs";

/// One synthesis's row of the summary table.
struct Tally {
    synthesis: String,
    notes: usize,
    placed: usize,
    checked: usize,
    applied: usize,
    refused: usize,
    cost: f64,
}

impl Tally {
    fn cells(&self) -> Vec<String> {
        vec![
            self.synthesis.clone(),
            self.notes.to_string(),
            self.placed.to_string(),
            self.checked.to_string(),
            self.applied.to_string(),
            self.refused.to_string(),
            format!("{:.3}", self.cost),
        ]
    }
}

/// One started run: the settling job (its record and folders) and what the sessions need.
struct Run<'a> {
    job: Job<'a>,
    mem: &'a Mem<'a>,
    session_env: &'a HashMap<String, String>,
    package: &'a Package,
    claude: &'a str,
    budget: f64,
    tallies: Vec<Tally>,
    spend_halted: bool,
    /// Any failure ends the run (`mem-auto`).
    stop_on_failure: bool,
    /// An intent could not be settled: no further candidate may be applied.
    unresolved: bool,
}

/// `Job.spent_up` for a record that has spent `cost` of `budget`.
fn spent_up(budget: f64, cost: f64) -> bool {
    budget - cost <= EPSILON
}

/// `re.findall(r"\{[A-Z_]+\}", text)`: the placeholders left in a brief.
fn placeholders(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (at, _) in text.match_indices('{') {
        let rest = &text[at + 1..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_uppercase() || *c == '_')
            .collect();
        if !name.is_empty() && rest[name.len()..].starts_with('}') {
            found.push(format!("{{{name}}}"));
        }
    }
    found
}

/// `sp.brief(name, briefs=INTEGRATE_BRIEFS, INPUT_FILE=...)`.
///
/// # Errors
/// The brief cannot be read, or a placeholder is left (Python's `AssertionError`).
pub(super) fn brief_text(package: &Package, name: &str, input: &Path) -> Step<String> {
    let embedded = if name == "place" {
        PLACE_BRIEF
    } else {
        CHECK_BRIEF
    };
    let text = match package {
        Package::At(folder) => {
            let path = folder.join(BRIEFS_PATH).join(format!("{name}-brief.md"));
            fs::read_to_string(&path).map_err(os(&path))?
        }
        Package::Absent => embedded.to_owned(),
    };
    let text = py::universal_newlines(&text).replace("{INPUT_FILE}", &input.to_string_lossy());
    let left = placeholders(&text);
    if left.is_empty() {
        return Ok(text);
    }
    Err(PyError::new(
        "AssertionError",
        format!("{name}-brief.md has unfilled placeholders: {left:?}"),
    ))
}

impl Run<'_> {
    fn root(&self) -> &Path {
        &self.job.root
    }

    fn cost(&self) -> f64 {
        self.job.record.cost_usd()
    }

    /// `Job.ask`: session `name` over `data` written to `work`; (answer, cost), or `None` with a failure recorded.
    fn ask(&mut self, name: &str, work: &Path, data: &PyValue) -> Step<Option<String>> {
        if spent_up(self.budget, self.cost()) {
            self.job.fail("budget spent")?;
            return Ok(None);
        }
        let serialized = dumps_with(data, Mode::Utf8, Layout::indented(1));
        if serialized.len() > MAX_INPUT_BYTES {
            self.job.fail(&format!(
                "{name} input refused: {} bytes exceeds {MAX_INPUT_BYTES} bytes",
                serialized.len()
            ))?;
            return Ok(None);
        }
        fs::create_dir_all(work).map_err(os(work))?;
        let input_file = work.join(format!("{name}.json"));
        fs::write(&input_file, serialized.as_bytes()).map_err(os(&input_file))?;
        let settings = self.root().join("settings.json");
        let hooks = PyValue::Dict(vec![("disableAllHooks".to_owned(), PyValue::Bool(true))]);
        fs::write(&settings, jobs::dumps(&hooks).as_bytes()).map_err(os(&settings))?;
        let brief = brief_text(self.package, name, &input_file)?;
        let started = Instant::now();
        let remaining = self.budget - self.cost();
        let spec = session_spec(self.claude, work, &brief, &settings, remaining);
        let cmd = headless::command(&spec);
        let log = work.join(format!("{name}.jsonl"));
        let done = session::run(&cmd, work, self.session_env, SESSION_TIMEOUT, &log)?;
        self.job.record.cost = PyValue::Float(self.cost() + done.cost);
        if let Some(tally) = self.tallies.last_mut() {
            tally.cost += done.cost;
        }
        self.job.log(&format!(
            "{name}: has_result={} error={} cost={:.3} wall={:.1}s answer={}",
            python_bool(done.has_result),
            python_bool(done.error),
            done.cost,
            started.elapsed().as_secs_f64(),
            answer_line(&done.answer)?
        ))?;
        if !self.accept_spend(name, done.cost_known, done.cost, remaining)? {
            return Ok(None);
        }
        if !done.has_result || done.error {
            let why = if done.has_result { "failed" } else { NO_COST };
            self.job.fail(&format!("{name} session {why}"))?;
            return Ok(None);
        }
        Ok(Some(done.answer.as_str().unwrap_or_default().to_owned()))
    }

    fn accept_spend(&mut self, name: &str, known: bool, cost: f64, remaining: f64) -> Step<bool> {
        if !known {
            self.spend_halted = true;
            self.job.fail(&format!("{name} session {NO_COST}"))?;
            return Ok(false);
        }
        if cost > remaining + EPSILON {
            self.spend_halted = true;
            self.job.fail("budget spent")?;
            return Ok(false);
        }
        Ok(true)
    }

    /// `ask_readable`: [`Run::ask`], and `None` with a failure recorded when the answer says the session could not
    /// read its file.
    fn ask_readable(
        &mut self,
        name: &str,
        work: &Path,
        cand: &Candidate,
        data: &PyValue,
    ) -> Step<Option<String>> {
        let asked = self.ask(name, work, data)?;
        if let Some(answer) = &asked {
            let lower = answer.to_lowercase();
            if UNREADABLE.iter().any(|phrase| lower.contains(phrase)) {
                self.job
                    .fail(&format!("{}: {UNREADABLE_FAILURE}", cand.synthesis))?;
                return Ok(None);
            }
        }
        Ok(asked)
    }

    /// `place_and_check`: the rows both sessions agree on; `None` (a failure recorded) when a session failed or an
    /// answer is malformed.
    fn place_and_check(
        &mut self,
        work: &Path,
        cand: &Candidate,
        counts: &mut Counts,
    ) -> Step<Option<Vec<Row>>> {
        let Some(placed) = self.ask_readable("place", work, cand, &place_input(cand))? else {
            return Ok(None);
        };
        let Some(lines) = answer_lines(&placed) else {
            self.job.fail(&format!(
                "{}: the place answer is not rows or none",
                cand.synthesis
            ))?;
            return Ok(None);
        };
        let (rows, refusals) = placement_rows(&lines, &offered_of(cand));
        (counts.placed, counts.refused) = (rows.len(), refusals.len());
        self.job
            .log(&format!("place refusals: {}", refusals.join("; ")))?;
        if rows.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let data = check_input(cand, &rows)?;
        let Some(checked) = self.ask_readable("check", work, cand, &data)? else {
            return Ok(None);
        };
        let kept = agreed(&rows, &checked);
        let ignored = ignored_lines(&rows, &checked);
        if !ignored.is_empty() {
            let shown: Vec<String> = ignored
                .iter()
                .take(3)
                .map(|line| line.chars().take(80).collect())
                .collect();
            self.job.log(&format!(
                "check: {} lines ignored: {}",
                ignored.len(),
                shown.join("; ")
            ))?;
        }
        let Some(kept) = kept else {
            self.job.fail(&format!(
                "{}: the check answer is not rows or none",
                cand.synthesis
            ))?;
            return Ok(None);
        };
        counts.checked = kept.len();
        Ok(Some(kept))
    }

    /// `apply_rows`: the rows applied with one `mem synthesis integrate`; (applied, refused) and the group
    /// recorded, or `None` (a failure recorded) when the command failed. The intent file written first lets the next
    /// run settle an apply this process did not live to record.
    fn apply_rows(
        &mut self,
        work: &Path,
        synthesis: &str,
        rows: &[Row],
        digests: &[(String, String)],
    ) -> Step<Option<(usize, usize)>> {
        let rows_file = work.join("rows.txt");
        let text: Vec<String> = rows.iter().map(row_line).collect();
        fs::write(&rows_file, format!("{}\n", text.join("\n"))).map_err(os(&rows_file))?;
        let group = new_group()?;
        let expected = expected_notes(rows, digests);
        let expect = work.join("expect-notes.json");
        fs::write(&expect, jobs::dumps(&expected).as_bytes()).map_err(os(&expect))?;
        let intent = Intent {
            group: group.clone(),
            synthesis: synthesis.to_owned(),
            notes: digests.to_vec(),
            run_id: self.job.record.run_id.clone(),
        };
        match write_intent(&self.job.folder, &intent) {
            Ok(()) => {}
            Err(Ok(why)) => {
                self.unresolved = true;
                self.job
                    .fail(&truncate_failure(&format!("{synthesis}: {}", why.0)))?;
                return Ok(None);
            }
            Err(Err(error)) => return Err(error),
        }
        let found = (self.job.mem)(&[
            "synthesis",
            "integrate",
            &rows_file.to_string_lossy(),
            "--group",
            &group,
            "--expect-notes",
            &expect.to_string_lossy(),
        ])?;
        self.job.log(&format!(
            "apply: exit {}\n{}\n{}",
            found.code,
            py::strip(&found.stdout),
            py::strip(&found.stderr)
        ))?;
        if found.code != 0 {
            let said = if found.stderr.is_empty() {
                &found.stdout
            } else {
                &found.stderr
            };
            let said: String = py::strip(said).chars().take(150).collect();
            self.job
                .fail(&format!("mem synthesis integrate failed: {said}"))?;
            self.unresolved = !reconcile(&mut self.job)?;
            return Ok(None);
        }
        let lines = py::splitlines(&found.stdout);
        for line in &lines {
            if let Some(id) = line.strip_prefix("group\t") {
                self.job.record.groups.push(GroupRecord {
                    handles: vec![format!("s:{synthesis}")],
                    group_id: id.to_owned(),
                    kind: "integrate".to_owned(),
                    undone: false,
                });
                write_record(&self.job.folder, &self.job.record)?;
            }
        }
        let count = |word: &str| {
            lines
                .iter()
                .filter(|line| {
                    line.strip_prefix(word)
                        .is_some_and(|rest| rest.starts_with('\t'))
                })
                .count()
        };
        Ok(Some((count("applied"), count("refused"))))
    }

    /// `integrate_synthesis`.
    fn integrate_synthesis(&mut self, index: usize, cand: &Candidate) -> Step<()> {
        self.tallies.push(Tally {
            synthesis: cand.synthesis.clone(),
            notes: cand.notes.len(),
            placed: 0,
            checked: 0,
            applied: 0,
            refused: 0,
            cost: 0.0,
        });
        let work = self.root().join("work").join(index.to_string());
        let mut counts = Counts::default();
        let kept = self.place_and_check(&work, cand, &mut counts);
        self.store_counts(&counts);
        let Some(kept) = kept? else {
            return Ok(()); // nothing is marked done: a failed session is tried again
        };
        if !kept.is_empty() {
            let mut digests: Vec<(String, String)> = Vec::new();
            for note in &cand.notes {
                match digests
                    .iter_mut()
                    .find(|(handle, _)| *handle == note.handle)
                {
                    Some(slot) => slot.1.clone_from(&note.digest),
                    None => digests.push((note.handle.clone(), note.digest.clone())),
                }
            }
            let applied = self.apply_rows(&work, &cand.synthesis, &kept, &digests);
            let Some((applied, refused)) = applied? else {
                return Ok(()); // a failed apply marks nothing done: the notes are offered again
            };
            if let Some(tally) = self.tallies.last_mut() {
                tally.applied = applied;
                tally.refused += refused;
            }
        }
        for note in &cand.notes {
            mark_done(&self.job.folder, &note.handle, &note.digest)?;
        }
        delete_intent(&self.job.folder)?;
        Ok(())
    }

    fn store_counts(&mut self, counts: &Counts) {
        if let Some(tally) = self.tallies.last_mut() {
            tally.placed = counts.placed;
            tally.checked = counts.checked;
            tally.refused = counts.refused;
        }
    }

    /// `candidates`: the synthesis candidates minus the notes the done list holds; `None` (a failure recorded) when
    /// `mem` gave none.
    fn candidates(&mut self) -> Step<Option<Vec<Candidate>>> {
        let found = (self.job.mem)(&["synthesis", "integrate", "--candidates"])?;
        let data = (found.code == 0)
            .then(|| parse_value(&found.stdout).ok().flatten())
            .flatten()
            .filter(|data| matches!(data, PyValue::List(_)));
        let Some(data) = data else {
            let said = if found.stderr.is_empty() {
                &found.stdout
            } else {
                &found.stderr
            };
            let said: String = py::strip(said).chars().take(150).collect();
            self.job.fail(&format!(
                "mem synthesis integrate --candidates failed: {said}"
            ))?;
            return Ok(None);
        };
        let done = read_done(&self.job.folder).map_err(|why| PyError::new("ValueError", why.0))?;
        let all = candidates_of(&data).map_err(|why| PyError::new("KeyError", why))?;
        Ok(Some(
            all.into_iter()
                .map(|mut cand| {
                    cand.notes.retain(|n| !done.is_done(&n.handle, &n.digest));
                    cand
                })
                .filter(|cand| !cand.notes.is_empty())
                .collect(),
        ))
    }

    /// `work_steps`.
    fn work_steps(&mut self) -> Step<()> {
        if !reconcile(&mut self.job)? {
            return Ok(());
        }
        let found = self.candidates()?;
        for (index, cand) in found.unwrap_or_default().iter().enumerate() {
            self.integrate_synthesis(index, cand)?;
            if self.spend_halted
                || self.unresolved
                || (self.stop_on_failure && !self.job.record.failures.is_empty())
                || self
                    .job
                    .record
                    .failures
                    .last()
                    .is_some_and(|last| last == "budget spent")
            {
                return Ok(());
            }
        }
        Ok(())
    }

    /// `_guarded`: anything after the lock that is no interrupt ends as a failure line; the closing commit always
    /// runs, an interrupt included.
    fn guarded(&mut self) -> Step<()> {
        let log = |text: &str| self.job.log(text);
        let started = history_commit(self.mem, "mem-integrate: before", &log);
        let body = started.and_then(|()| self.work_steps());
        let body = match body {
            Err(error) if interrupt::requested().is_none() => self.job.fail(&truncate_failure(
                &format!("{}: {}", error.name, error.message),
            )),
            other => other,
        };
        let log = |text: &str| self.job.log(text);
        let after = history_commit_finishing(self.mem, "mem-integrate: after", &log);
        body.and(after)
    }

    /// `report`.
    fn report(&self) {
        let mut lines: Vec<String> = Vec::new();
        if !self.tallies.is_empty() {
            lines.push(table(&self.tallies));
        }
        lines.extend(
            self.job
                .record
                .failures
                .iter()
                .map(|text| format!("failed: {text}")),
        );
        lines.push(format!(
            "cost: {:.3} USD of {:.2}; run {}",
            self.cost(),
            self.budget,
            self.job.record.run_id
        ));
        text_mode::write_stdout(&format!("{}\n", lines.join("\n")));
    }
}

#[derive(Default)]
struct Counts {
    placed: usize,
    checked: usize,
    refused: usize,
}

/// `{h: digests[h] for h in dict.fromkeys(r.note for r in rows)}`: the notes the rows name, with their digests.
fn expected_notes(rows: &[Row], digests: &[(String, String)]) -> PyValue {
    let mut named: Vec<(String, PyValue)> = Vec::new();
    for row in rows {
        if named.iter().all(|(handle, _)| *handle != row.note) {
            let digest = digests
                .iter()
                .find(|(handle, _)| *handle == row.note)
                .map(|(_, digest)| digest.clone())
                .unwrap_or_default();
            named.push((row.note.clone(), PyValue::Str(digest)));
        }
    }
    PyValue::Dict(named)
}

fn text(value: impl Into<String>) -> PyValue {
    PyValue::Str(value.into())
}

fn pair(key: &str, value: PyValue) -> (String, PyValue) {
    (key.to_owned(), value)
}

fn key_error(name: &str) -> PyError {
    PyError::new("KeyError", format!("'{name}'"))
}

/// The text of a unit of a part.
fn unit_text(unit: &PyValue) -> Result<&str, PyError> {
    match unit.get("text") {
        Some(PyValue::Str(found)) => Ok(found),
        Some(_) => Err(PyError::new("TypeError", "a unit text is no string")),
        None => Err(key_error("text")),
    }
}

/// `check_input`: what the check session reads: each proposed row with the note's claim and the text it would touch.
///
/// # Errors
/// The `KeyError` or `TypeError` Python dies of for a unit with no text.
pub(super) fn check_input(cand: &Candidate, rows: &[Row]) -> Step<PyValue> {
    let mut part_texts: Vec<(String, PyValue)> = Vec::new();
    let mut items = Vec::new();
    for row in rows {
        let part = cand
            .parts
            .iter()
            .find(|p| format!("s:{}#{}", cand.synthesis, p.section) == row.target)
            .ok_or_else(|| key_error(&row.target))?;
        let claim = cand
            .notes
            .iter()
            .rev()
            .find(|n| n.handle == row.note)
            .map(|n| n.claim.clone())
            .ok_or_else(|| key_error(&row.note))?;
        let mut item = vec![pair("row", text(row_line(row))), pair("claim", text(claim))];
        match &row.action {
            Action::Append => {
                if part_texts.iter().all(|(target, _)| *target != row.target) {
                    let texts = part
                        .units
                        .iter()
                        .map(unit_text)
                        .collect::<Result<Vec<_>, _>>()?;
                    part_texts.push((row.target.clone(), text(texts.join(" "))));
                }
                item.push(pair("part", text(row.target.clone())));
            }
            Action::Unit(number) => {
                // The number is digits only (`[1-9][0-9]*`): one too big for `usize` is past the list as well.
                let index_error = || PyError::new("IndexError", "list index out of range");
                let at: usize = number.parse().map_err(|_| index_error())?;
                let unit = part.units.get(at.wrapping_sub(1)).ok_or_else(index_error)?;
                item.push(pair(
                    "unit",
                    PyValue::Int(i128::try_from(at).unwrap_or(i128::MAX)),
                ));
                item.push(pair("sentence", text(unit_text(unit)?)));
            }
        }
        items.push(PyValue::Dict(item));
    }
    Ok(PyValue::Dict(vec![
        pair("parts", PyValue::Dict(part_texts)),
        pair("rows", PyValue::List(items)),
    ]))
}

/// `table`: the summary, columns left-aligned, no trailing blanks.
fn table(tallies: &[Tally]) -> String {
    let mut rows: Vec<Vec<String>> = vec![COLUMNS.iter().map(|c| (*c).to_owned()).collect()];
    rows.extend(tallies.iter().map(Tally::cells));
    let widths: Vec<usize> = (0..COLUMNS.len())
        .map(|i| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0))
        .collect();
    rows.iter()
        .map(|row| {
            let cells: Vec<String> = row
                .iter()
                .zip(&widths)
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect();
            cells.join(" | ").trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `--claude`, else `CLAUDE_CODE_EXECPATH`, else the `claude` on the `PATH`.
fn claude_of(given: &cli::Args, env: &Env) -> String {
    given
        .claude
        .clone()
        .or_else(|| env.get("CLAUDE_CODE_EXECPATH").map(str::to_owned))
        .or_else(|| {
            mem_core::platform::executables::resolve(
                "claude",
                Some(env.get_exact("PATH").unwrap_or("")),
                true,
            )
        })
        .unwrap_or_default()
}

/// The call's environment with the leftovers of the session that started this process dropped.
fn without_session_vars(env: &Env) -> Env {
    let mut vars = env.vars().clone();
    env::without_session_vars(&mut vars);
    Env::from_vars(
        cfg!(windows),
        vars.into_iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value))),
    )
}

/// The failure that ended a run before or after the guarded part: the traceback of Python, exit 1.
fn crashed(error: &PyError) -> i32 {
    text_mode::write_stderr(&format!("{NAME}: {}\n", error.text()));
    1
}

/// `cmd_run`: the exit code (0 as Python's, 1 for what Python lets out as a traceback), or 128 plus the signal of an
/// interrupt.
pub(super) fn command(places: &Places, env: &Env, given: &cli::Args) -> i32 {
    let claude = claude_of(given, env);
    let Some(child) = Child::of(&without_session_vars(env), places.store) else {
        return 2;
    };
    interrupt::install();
    let lock = match jobs::take_lock(&places.auto) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            text_mode::write_stdout("mem-integrate: a run holds the lock\n");
            return 0;
        }
        Err(error) => return crashed(&error),
    };
    let budget = super::dry_run::budget_of(given.budget.as_deref());
    let code = locked(places, &child, &claude, budget);
    locks::release(lock);
    code
}

/// What a run that `mem-auto` started did.
pub(crate) struct Finished {
    pub run_id: String,
    pub cost: f64,
    pub failures: Vec<String>,
    /// Each committed group with the handles it changed.
    pub groups: Vec<(String, Vec<String>)>,
    /// A spend or an unsettled intent stopped it.
    pub halted: bool,
}

/// `run_locked(..., stop_on_failure=True)` for a caller that holds the run lock and installed the interrupt handlers.
pub(super) fn finished(
    places: &Places,
    child: &Child,
    claude: &str,
    budget: f64,
) -> Step<Finished> {
    let mem = child.mem(places.store);
    let call = |args: &[&str]| mem.call(args);
    let run = start(places, child, &mem, &call, claude, (budget, true))?;
    let record = &run.job.record;
    Ok(Finished {
        run_id: record.run_id.clone(),
        cost: record.cost_usd(),
        failures: record.failures.clone(),
        groups: record
            .groups
            .iter()
            .map(|group| (group.group_id.clone(), group.handles.clone()))
            .collect(),
        halted: run.spend_halted || run.unresolved,
    })
}

/// `run_locked` and the report, for a caller that holds the lock.
fn locked(places: &Places, child: &Child, claude: &str, budget: f64) -> i32 {
    let mem = child.mem(places.store);
    let call = |args: &[&str]| mem.call(args);
    let outcome = start(places, child, &mem, &call, claude, (budget, false));
    if let Some(signal) = interrupt::requested() {
        text_mode::write_stderr(&format!(
            "{NAME}: interrupted by {}\n",
            interrupt::name(signal)
        ));
        return interrupt::exit_code(signal);
    }
    match outcome {
        Ok(run) => {
            run.report();
            0
        }
        Err(error) => crashed(&error),
    }
}

fn start<'a>(
    places: &'a Places,
    child: &'a Child,
    mem: &'a Mem<'a>,
    call: &'a dyn Fn(&[&str]) -> Step<crate::driver::mem_child::Done>,
    claude: &'a str,
    (budget, stop_on_failure): (f64, bool),
) -> Step<Run<'a>> {
    let run_id = format!("{}-{}", jobs::clock("%Y%m%d-%H%M%S")?, std::process::id());
    let record = RunRecord::new(&run_id, &jobs::clock("%Y-%m-%dT%H:%M:%S%z")?);
    let root: PathBuf = places.folder.join(&run_id);
    let mut run = Run {
        job: Job {
            store: places.store,
            folder: places.folder.clone(),
            root: root.clone(),
            record,
            mem: call,
        },
        mem,
        session_env: &child.session,
        package: &child.package,
        claude,
        budget,
        tallies: Vec::new(),
        spend_halted: false,
        stop_on_failure,
        unresolved: false,
    };
    files::private_dir(&root).map_err(os(&root))?;
    write_record(&run.job.folder, &run.job.record)?;
    if claude.is_empty() {
        run.job
            .fail("no claude binary (--claude, CLAUDE_CODE_EXECPATH or PATH)")?;
    } else {
        run.guarded()?;
    }
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::{Tally, check_input, placeholders, table};
    use mem_core::integrate::plan::{Candidate, Note, Part};
    use mem_core::notes::{Action, Row};
    use mem_core::py::json::value::{PyValue, parse_value};

    fn tally(name: &str, cost: f64) -> Tally {
        Tally {
            synthesis: name.to_owned(),
            notes: 2,
            placed: 1,
            checked: 1,
            applied: 1,
            refused: 0,
            cost,
        }
    }

    #[test]
    fn the_table_aligns_columns_and_has_no_trailing_blanks() {
        let shown = table(&[tally("alpha", 0.0123), tally("b", 1.0)]);
        let lines: Vec<&str> = shown.lines().collect();
        assert_eq!(
            lines[0],
            "synthesis | notes | placed | checked | applied | refused | cost"
        );
        assert_eq!(
            lines[1],
            "alpha     | 2     | 1      | 1       | 1       | 0       | 0.012"
        );
        assert!(lines.iter().all(|line| *line == line.trim_end()));
    }

    #[test]
    fn a_placeholder_is_braces_around_capitals_and_underscores() {
        assert_eq!(placeholders("a {X_Y} {x} {} {A"), ["{X_Y}"]);
    }

    fn candidate() -> Candidate {
        let units = parse_value(r#"[{"n": 1, "text": "One."}, {"n": 2, "text": "Two."}]"#)
            .unwrap()
            .unwrap();
        let PyValue::List(units) = units else {
            panic!("a list")
        };
        Candidate {
            synthesis: "alpha".into(),
            notes: vec![Note {
                handle: "n1".into(),
                digest: "d".into(),
                claim: "A claim.".into(),
            }],
            parts: vec![Part {
                section: "basics".into(),
                fingerprint: "ab12".into(),
                units,
            }],
        }
    }

    fn row(action: Action) -> Row {
        Row {
            note: "n1".into(),
            target: "s:alpha#basics".into(),
            action,
            fingerprint: "ab12".into(),
        }
    }

    #[test]
    fn the_check_input_shows_the_part_for_an_append_and_the_unit_sentence_for_a_unit() {
        let cand = candidate();
        let shown = check_input(&cand, &[row(Action::Append)]).unwrap();
        let dumped = shown.dumps(mem_core::py::json::Mode::Utf8);
        assert!(dumped.contains(r#""parts": {"s:alpha#basics": "One. Two."}"#));
        let shown = check_input(&cand, &[row(Action::Unit("2".into()))]).unwrap();
        let dumped = shown.dumps(mem_core::py::json::Mode::Utf8);
        assert!(
            dumped.contains(r#""unit": 2, "sentence": "Two.""#),
            "{dumped}"
        );
        assert!(dumped.contains(r#""parts": {}"#));
    }

    #[test]
    fn a_unit_number_past_the_list_is_an_index_error_however_large() {
        let cand = candidate();
        for number in ["3", "99999999999999999999999999"] {
            let error = check_input(&cand, &[row(Action::Unit(number.into()))]).unwrap_err();
            assert_eq!(
                error.text(),
                "IndexError: list index out of range",
                "{number}"
            );
        }
    }
}
