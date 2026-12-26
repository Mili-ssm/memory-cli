//! The reference step of one synthesis (`backfill.py` `backfill_one`, `references.py`): one read-only session for the
//! due parts, its answer turned into `mem synthesis refs` proposals, the parts it settled kept in the done list.
//! The session never writes: a wrong answer can be a wrong reference, never a changed sentence.

use super::lean::refs_total;
use super::pipeline::{CHEAP, Context, brief, read_text};
use crate::driver::Stop;
use crate::driver::paths::{make_dir, make_dirs, permission_rule};
use crate::driver::session::{answer_text, python_bool};
use crate::driver::{Step, os, session};
use mem_core::files::resolve;
use mem_core::headless::{self, NO_COST, Parsed, Session};
use mem_core::platform::{files as platform_files, interrupt};
use mem_core::py::quote::unquote;
use mem_core::py::{self, PyError, repr, repr_float};
use mem_core::synthesize::answer::parse_answer;
use mem_core::synthesize::backfill::{BackfillRow, backfill_row, proposals};
use mem_core::synthesize::done::{Done, parse_done};
use mem_core::synthesize::sections::{Part, parts_of};
use mem_core::synthesize::select::{Selected, input_notes, input_units, select};
use mem_core::synthesize::table::MemCheck;
use mem_core::synthesize::units_view::fingerprint;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// `references.TIMEOUT`.
const SESSION_TIMEOUT: Duration = Duration::from_mins(15);

/// The entries of one synthesis in the done list: part handle and fingerprint, in the order they were set.
pub(super) type Entries = Vec<(String, String)>;

/// The stop a pending interrupt stands for.
pub(super) fn keyboard_interrupt() -> Stop {
    Stop::Interrupted(interrupt::requested().unwrap_or(2))
}

/// Whether an error is the interrupt's: any error while one is pending (the sessions and `mem` children stop by
/// themselves with an error, which must not be counted as a failure of the step).
pub(super) fn interrupted() -> bool {
    interrupt::requested().is_some()
}

/// A text that does not parse into parts (a YAML tag this build does not judge).
fn unreadable() -> PyError {
    PyError::value(
        "the synthesis cannot be read: its frontmatter has a YAML tag this build does not judge",
    )
}

/// `document.load_one(path).parts`: the parts of the synthesis file; a file that cannot be read has none.
///
/// # Errors
/// A synthesis whose parts cannot be judged.
pub(super) fn parts_at(path: &Path) -> Step<Vec<Part>> {
    match read_text(path) {
        Ok(text) => parts_of(&text).map_err(|_| unreadable().into()),
        Err(_) => Ok(Vec::new()),
    }
}

/// `references.select` for the synthesis at `path`.
///
/// # Errors
/// A synthesis whose parts cannot be judged.
pub(super) fn select_at(path: &Path, done: &BTreeMap<String, String>) -> Step<Vec<Selected>> {
    Ok(select(&parts_at(path)?, done))
}

/// `references.load_done`: the list, or `None` for a file that exists and is no done list.
pub(super) fn load_done(path: &Path) -> Option<Done> {
    match fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Done::absent()),
        Err(_) => None,
        Ok(bytes) => parse_done(&String::from_utf8(bytes).ok()?).ok(),
    }
}

/// `references.save_done`: the entries of one synthesis merged into the file as it is now.
///
/// # Errors
/// What Python raises: the folder or the file cannot be written, or the file is no done list.
pub(super) fn save_done(path: &Path, store: &Path, handle: &str, entries: &Entries) -> Step<()> {
    if let Some(parent) = path.parent() {
        make_dirs(parent)?;
    }
    let Some(done) = load_done(path) else {
        return Err(
            PyError::value(format!("{} is not a readable done list", path.display())).into(),
        );
    };
    let text = done.saved(&store.to_string_lossy(), handle, entries);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let tmp = path.with_file_name(format!(
        "{}.{}.tmp",
        name.unwrap_or_default(),
        std::process::id()
    ));
    fs::write(&tmp, text).map_err(os(&tmp))?;
    platform_files::replace(&tmp, path)
        .map_err(os(path))
        .map_err(Stop::from)
}

/// A row as Python's `repr` of its dict shows it in the log.
fn row_repr(row: &BackfillRow) -> String {
    let mem_check = match row.mem_check {
        MemCheck::NotRun => "'-'".to_owned(),
        MemCheck::Exit(code) => code.to_string(),
    };
    format!(
        "{{'synthesis': {}, 'parts': {}, 'units': {}, 'proposed': {}, 'applied': {}, 'refused': {}, 'none': {}, \
         'unreadable': {}, 'repeated': {}, 'mem_check': {mem_check}, 'cost': {}, 'status': {}}}",
        repr(&row.synthesis),
        row.parts,
        row.units,
        row.proposed,
        row.applied,
        row.refused,
        row.none,
        row.unreadable,
        row.repeated,
        repr_float(row.cost),
        repr(&row.status),
    )
}

/// One synthesis's reference session: its steps put what they learn in `row` and in `done`.
struct One<'a> {
    ctx: &'a Context,
    root: &'a Path,
    handle: &'a str,
    parts: &'a [Selected],
    budget: f64,
    done: &'a mut Entries,
    row: BackfillRow,
}

impl One<'_> {
    fn path(&self) -> PathBuf {
        self.ctx
            .store
            .join("syntheses")
            .join(format!("{}.md", self.handle))
    }

    fn work(&self) -> PathBuf {
        self.root.join(self.handle).join("work")
    }

    fn steps(&mut self) -> Step<()> {
        let session = self.session()?;
        if !session.has_result {
            self.row.status = format!("failed: {NO_COST}");
            return Ok(());
        }
        if session.error {
            "failed: session error".clone_into(&mut self.row.status);
            return Ok(());
        }
        let answer = answer_text(&session.answer, "").map_err(|_| {
            PyError::new(
                "TypeError",
                format!(
                    "expected string or bytes-like object, got '{}'",
                    crate::driver::session::type_name(&session.answer)
                ),
            )
        })?;
        let said = parse_answer(answer);
        self.row.unreadable = said.unreadable;
        self.row.repeated = said.repeated;
        if said.found.is_empty() && !said.nothing {
            "failed: no readable line in the answer".clone_into(&mut self.row.status);
            return Ok(());
        }
        let made = proposals(self.handle, self.parts, &said.found);
        self.row.none += made.none;
        for line in &made.logs {
            self.ctx.log(line)?;
        }
        self.row.proposed = made.lines.len();
        if !made.lines.is_empty() && !self.apply(&made.lines)? {
            return Ok(());
        }
        self.mark_done(&said.found)
    }

    /// `_session`: the input files, the read-only session, its line in the log.
    fn session(&mut self) -> Step<Parsed> {
        let work = self.work();
        let path = self.path();
        let parts = parts_at(&path)?;
        let (units, notes) = (
            work.join("units-backfill.md"),
            work.join("notes-backfill.md"),
        );
        fs::write(&units, input_units(&parts, self.parts)).map_err(os(&units))?;
        let base = path.parent().unwrap_or(Path::new(""));
        let listing = input_notes(self.parts, |target| {
            let file = target.split('#').next().unwrap_or("");
            resolve(&base.join(unquote(file)))
                .to_string_lossy()
                .into_owned()
        });
        fs::write(&notes, listing).map_err(os(&notes))?;
        let skill = self.ctx.skill();
        let prompt = brief(
            "backfill",
            skill.as_deref(),
            &[
                ("SLUG", self.handle),
                ("UNITS_FILE", &units.to_string_lossy()),
                ("NOTES_FILE", &notes.to_string_lossy()),
            ],
        )?;
        let spec = Session {
            claude: self.ctx.claude.clone(),
            prompt,
            model: "haiku".to_owned(),
            settings: self.ctx.settings.clone(),
            effort: Some(CHEAP.to_owned()),
            plugin_dir: None,
            // only Read exists, and the rules allow it inside the work folder and the store: no shell, no web, no write
            tools: Some(vec!["Read".to_owned()]),
            allowed: vec![
                permission_rule("Read", &work),
                permission_rule("Read", &self.ctx.store),
            ],
            disallowed: Vec::new(),
            max_budget: Some(self.budget),
            agent: None,
        };
        let log = self.root.join(self.handle).join("backfill.jsonl");
        let start = Instant::now();
        let done = session::run(
            &headless::command(&spec),
            &work,
            &self.ctx.env,
            SESSION_TIMEOUT,
            &log,
        )?;
        self.row.cost = done.cost;
        self.ctx.log(&format!(
            "{}: session has_result={} error={} cost={:.3} wall={:.0}s denied={} tool_errors={}",
            self.handle,
            python_bool(done.has_result),
            python_bool(done.error),
            done.cost,
            start.elapsed().as_secs_f64(),
            done.denied,
            done.tool_errors
        ))?;
        Ok(done)
    }

    /// `_apply`: the proposals through `mem synthesis refs`; false when the command failed (`status` says so).
    fn apply(&mut self, lines: &[String]) -> Step<bool> {
        let file = self.work().join("proposals.txt");
        let text = lines.iter().fold(String::new(), |all, ln| all + ln + "\n");
        fs::write(&file, text).map_err(os(&file))?;
        let target = format!("s:{}", self.handle);
        let out = self.ctx.mem().call(&[
            "synthesis",
            "refs",
            &target,
            "--file",
            &file.to_string_lossy(),
        ])?;
        let totals: Vec<_> = out.stdout.split('\n').filter_map(refs_total).collect();
        for line in py::splitlines(&out.stdout) {
            if line.starts_with("refused: ") {
                self.ctx.log(&format!("{}: {line}", self.handle))?;
            }
        }
        let Some(&(added, _, refused)) = totals.last().filter(|_| out.code == 0) else {
            let said = [py::strip(&out.stderr), py::strip(&out.stdout)]
                .into_iter()
                .find(|text| !text.is_empty())
                .map_or_else(|| format!("exit {}", out.code), str::to_owned);
            self.row.status = format!(
                "failed: refs: {}",
                said.chars().take(80).collect::<String>()
            );
            return Ok(false);
        };
        self.row.applied = added;
        self.row.refused = refused;
        Ok(true)
    }

    /// `_mark_done`: a part is done when the answer had no unreadable line (every selected part, even one without a
    /// line: the session judged it had nothing to link) or when a readable line names it; with an unreadable line the
    /// other parts may be the ones it was about, so they are sent again next run. The fingerprint ignores
    /// references, so adding them keeps it.
    fn mark_done(
        &mut self,
        found: &[(String, mem_core::synthesize::sections::Number, String)],
    ) -> Step<()> {
        let now: Vec<(String, String)> = parts_at(&self.path())?
            .iter()
            .map(|part| (part.handle.clone(), fingerprint(&part.text)))
            .collect();
        for chosen in self.parts {
            let named = found.iter().any(|(part, _, _)| *part == chosen.handle);
            let Some((_, print)) = now
                .iter()
                .rev()
                .find(|(handle, _)| *handle == chosen.handle)
            else {
                continue;
            };
            if self.row.unreadable == 0 || named {
                match self
                    .done
                    .iter_mut()
                    .find(|(handle, _)| *handle == chosen.handle)
                {
                    Some(entry) => entry.1.clone_from(print),
                    None => self.done.push((chosen.handle.clone(), print.clone())),
                }
            }
        }
        Ok(())
    }
}

/// `backfill_one`: one session for the selected `parts` of synthesis `handle`; the row never raises (but for an
/// interrupt). Marks the parts in `done` only when the answer was parsed. The `mem check` and the row's line in the
/// log come last, whatever happened (Python's `finally`), an interrupt included.
///
/// # Errors
/// The work folder cannot be made; the `mem` binary cannot run; the log cannot be written; an interrupt.
pub(super) fn backfill_one(
    ctx: &Context,
    (root, handle): (&Path, &str),
    parts: &[Selected],
    budget: f64,
    done: &mut Entries,
) -> Step<BackfillRow> {
    let units = parts.iter().map(|p| p.units.len()).sum();
    let mut step = One {
        ctx,
        root,
        handle,
        parts,
        budget,
        done,
        row: backfill_row(handle, parts.len(), units, "ok"),
    };
    make_dirs(&root.join(handle))?;
    make_dir(&step.work())?;
    let outcome = step.steps();
    let stopped = match outcome {
        Err(error) if interrupted() => Some(error),
        Err(error) => {
            let error = error.error();
            let said = format!("failed: {}: {}", error.name, error.message);
            step.row.status = said.chars().take(100).collect();
            None
        }
        Ok(()) => None,
    };
    let checked = ctx.mem().call_finishing(&["check"], None)?;
    step.row.mem_check = MemCheck::Exit(checked.code);
    ctx.log(&format!("{handle}: {}", row_repr(&step.row)))?;
    match stopped {
        Some(_) => Err(keyboard_interrupt()),
        None => Ok(step.row),
    }
}

/// `add_references`: the reference step of a topic (all its parts are due, whatever the done list says): `None` when
/// no part is due. `root` holds the step's own folder `root/<handle>`; `done` receives the parts the answer settled.
///
/// # Errors
/// What `backfill_one` and the selection raise.
pub(super) fn add_references(
    ctx: &Context,
    (root, handle): (&Path, &str),
    budget: f64,
    done: &mut Entries,
) -> Step<Option<BackfillRow>> {
    let path = ctx.store.join("syntheses").join(format!("{handle}.md"));
    let parts = select_at(&path, &BTreeMap::new())?;
    if parts.is_empty() {
        return Ok(None);
    }
    backfill_one(ctx, (root, handle), &parts, budget, done).map(Some)
}
