//! The lean loop (`_Loop`, `lean_loop`): check (one line per unsupported claim), one fixer that changes only the
//! listed sentences, one check scoped to what the fixer reports, and when it still lists claims one delete-only step;
//! no third pass. Every step is its own session.

use super::guard::guard;
use super::pipeline::{self, Ask, CHEAP, Context, NOT_GIVEN, read_text};
use crate::driver::jobs;
use crate::driver::session::answer_text;
use crate::driver::{Step, os};
use mem_core::headless::{NO_COST, Parsed};
use mem_core::py::json::value::PyValue;
use mem_core::py::{self, PyError};
use mem_core::synthesize::report::{Report, parse_report, ref_lines, scope_text};
use mem_core::synthesize::sections::{Unjudged, parts_of, resolve_parts};
use mem_core::synthesize::summary::Summary;
use mem_core::synthesize::units_view::units_text;
use std::fs;
use std::path::{Path, PathBuf};

/// `DELETE_ONLY`: what the last pass adds to the fixer's brief.
const DELETE_ONLY: &str = "
## Additional instruction for this step: delete only

This is the last pass. For every claim the report lists, delete that sentence from its part: ignore any replacement
sentence, write no new text, and leave every other character of the part as it is.
";

/// Why the loop ends before its last step, or what raised.
enum Halt {
    /// `StopError`, or a synthesis the loop will not send to a model: the topic fails with this reason.
    Stop(String),
    Raised(PyError),
}

impl From<PyError> for Halt {
    fn from(error: PyError) -> Self {
        Self::Raised(error)
    }
}

type Flow<T> = Result<T, Halt>;

/// What one check's `REF:` lines led to (`refs` of `lean_loop`).
#[derive(Debug, Default)]
struct RefsRow {
    check: usize,
    reported: usize,
    malformed: usize,
    lines: usize,
    applied: usize,
    refused: usize,
    reasons: Vec<String>,
    error: String,
}

/// What the loop returns.
#[derive(Default)]
pub(super) struct Done {
    pub first: Option<Report>,
    pub why: String,
    pub fixes: usize,
    pub deleted: usize,
    pub scope_violations: Vec<String>,
    pub reverted: Vec<String>,
    refs: Vec<RefsRow>,
}

fn int(count: usize) -> PyValue {
    PyValue::Int(i128::try_from(count).unwrap_or(i128::MAX))
}

fn strings(items: &[String]) -> PyValue {
    PyValue::List(
        items
            .iter()
            .map(|item| PyValue::Str(item.clone()))
            .collect(),
    )
}

impl Done {
    /// `json.dumps` of the result without `arm_count`, as the topic's log line holds it.
    pub(super) fn json(&self) -> String {
        let refs = self
            .refs
            .iter()
            .map(|row| {
                PyValue::Dict(vec![
                    ("check".to_owned(), int(row.check)),
                    ("reported".to_owned(), int(row.reported)),
                    ("malformed".to_owned(), int(row.malformed)),
                    ("lines".to_owned(), int(row.lines)),
                    ("applied".to_owned(), int(row.applied)),
                    ("refused".to_owned(), int(row.refused)),
                    ("reasons".to_owned(), strings(&row.reasons)),
                    ("error".to_owned(), PyValue::Str(row.error.clone())),
                ])
            })
            .collect();
        jobs::dumps(&PyValue::Dict(vec![
            ("why".to_owned(), PyValue::Str(self.why.clone())),
            ("fixes".to_owned(), int(self.fixes)),
            ("deleted".to_owned(), int(self.deleted)),
            (
                "scope_violations".to_owned(),
                strings(&self.scope_violations),
            ),
            ("reverted".to_owned(), strings(&self.reverted)),
            ("refs".to_owned(), PyValue::List(refs)),
        ]))
    }
}

/// `int(text)` of the digits a report holds, as a count (saturating past `usize`).
fn count(number: &mem_core::synthesize::sections::Number) -> usize {
    number.place().unwrap_or(usize::MAX)
}

/// `_record_refs_result`'s `REFS_TOTAL.findall`: the (added, removed, refused) of a `s:<handle>: added A, removed R,
/// refused F` line.
fn refs_total(line: &str) -> Option<(usize, usize, usize)> {
    let rest = line.strip_prefix("s:")?;
    let (word, tail) = rest.split_at(rest.find(py::is_space)?);
    word.strip_suffix(':').filter(|name| !name.is_empty())?;
    let tail = tail.strip_prefix(" added ")?;
    let (added, tail) = tail.split_once(", removed ")?;
    let (removed, refused) = tail.split_once(", refused ")?;
    let digits = |text: &str| {
        let digits = text.trim_end_matches(py::is_space);
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| digits.parse::<usize>().unwrap_or(usize::MAX))
    };
    let blank = refused.trim_start_matches(|c: char| c.is_ascii_digit());
    let refused_digits = &refused[..refused.len() - blank.len()];
    blank.chars().all(py::is_space).then_some(()).and(Some((
        digits(added)?,
        digits(removed)?,
        digits(refused_digits)?,
    )))
}

/// The loop of one topic.
struct Loop<'a> {
    ctx: &'a Context,
    base: &'a Path,
    work: &'a Path,
    topic: &'a str,
    sessions: &'a mut Vec<Summary>,
    /// USD this topic may still spend when it started.
    budget: f64,
    roots: &'a [PathBuf],
    out: Done,
}

impl Loop<'_> {
    fn synthesis(&self) -> PathBuf {
        self.ctx
            .store
            .join("syntheses")
            .join(format!("{}.md", self.topic))
    }

    /// `left`: USD still allowed for this topic's next session.
    fn left(&self) -> f64 {
        self.budget - self.sessions.iter().fold(0.0, |total, s| total + s.cost)
    }

    fn fill(&self) -> Vec<(&'static str, String)> {
        vec![
            ("TOPIC", self.topic.to_owned()),
            ("SLUG", self.topic.to_owned()),
            ("STORE", self.ctx.store.to_string_lossy().into_owned()),
            ("WORK_DIR", self.work.to_string_lossy().into_owned()),
        ]
    }

    fn brief(&self, name: &str, extra: &[(&'static str, String)]) -> Flow<String> {
        let all: Vec<(&str, String)> = self
            .fill()
            .into_iter()
            .chain(extra.iter().cloned())
            .collect();
        let given: Vec<(&str, &str)> = all
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        Ok(pipeline::brief(name, self.ctx.skill().as_deref(), &given)?)
    }

    /// `step`: one session.
    fn step(&mut self, role: &str, model: &str, text: &str, level: Option<&str>) -> Flow<Parsed> {
        let remaining = self.left();
        if remaining <= 0.0 {
            return Err(Halt::Stop("budget spent".to_owned()));
        }
        let log = self
            .base
            .join(format!("{:02}-{role}.jsonl", self.sessions.len() + 1));
        let (done, wall) = pipeline::run_session(
            self.ctx,
            &Ask {
                model,
                prompt: text,
                work: self.work,
                log: &log,
                effort: level,
                agent: None,
                max_budget: Some(remaining),
                roots: self.roots,
            },
        )?;
        self.sessions
            .push(pipeline::summarize(role, model, &done, wall)?);
        if !done.has_result {
            return Err(Halt::Stop(NO_COST.to_owned()));
        }
        Ok(done)
    }

    /// `check`: the units file, one checker session, the report it wrote.
    fn check(&mut self, n: usize, scope: &str) -> Flow<Option<Report>> {
        let report = self.work.join(format!("report-{n}.md"));
        match fs::remove_file(&report) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(os(&report)(error).into()),
        }
        let units = self.work.join(format!("units-{n}.md"));
        let text = read_text(&self.synthesis())?;
        let parts = match parts_of(&text) {
            Ok(parts) if !parts.is_empty() => parts,
            Ok(_) => return Err(Halt::Stop("the synthesis has no parts to check".to_owned())),
            Err(Unjudged) => {
                return Err(Halt::Stop(
                    "the synthesis cannot be read: its frontmatter has a YAML tag this build does not judge".to_owned(),
                ));
            }
        };
        fs::write(&units, units_text(&parts)).map_err(os(&units))?;
        let brief = self.brief(
            "checker",
            &[
                ("REPORT_FILE", report.to_string_lossy().into_owned()),
                ("PARTS", scope.to_owned()),
                ("UNITS_FILE", units.to_string_lossy().into_owned()),
            ],
        )?;
        self.step("checker", "haiku", &brief, Some(CHEAP))?;
        if !report.is_file() {
            return Ok(None);
        }
        Ok(parse_report(&read_text(&report)?))
    }

    /// `apply_refs`: the report's `REF:` lines through `mem synthesis refs`, before anything changes the text their
    /// numbers refer to. A failure is recorded, never raised.
    fn apply_refs(&mut self, n: usize, report: Option<&Report>) -> Flow<()> {
        let Some(report) = report.filter(|r| !r.refs.is_empty() || r.ref_malformed > 0) else {
            return Ok(());
        };
        let lines = ref_lines(&report.refs);
        let mut row = RefsRow {
            check: n,
            reported: report.refs.len(),
            malformed: report.ref_malformed,
            lines: lines.len(),
            ..RefsRow::default()
        };
        if !lines.is_empty() {
            let proposals = self.work.join(format!("refs-{n}.txt"));
            let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
            fs::write(&proposals, text).map_err(os(&proposals))?;
            let target = format!("s:{}", self.topic);
            match self.ctx.mem().call(&[
                "synthesis",
                "refs",
                &target,
                "--file",
                &proposals.to_string_lossy(),
            ]) {
                Err(error) if error.name == "OSError" => row.error = error.message,
                Err(error) => return Err(error.into()),
                Ok(done) => {
                    let totals: Vec<_> = done.stdout.split('\n').filter_map(refs_total).collect();
                    match totals.last() {
                        Some(&(added, removed, refused)) if done.code == 0 => {
                            row.applied = added + removed;
                            row.refused = refused;
                            row.reasons = py::splitlines(&done.stdout)
                                .into_iter()
                                .filter_map(|line| line.strip_prefix("refused: "))
                                .map(str::to_owned)
                                .collect();
                        }
                        _ => {
                            let said = [py::strip(&done.stderr), py::strip(&done.stdout)]
                                .into_iter()
                                .find(|text| !text.is_empty())
                                .map_or_else(|| format!("exit {}", done.code), str::to_owned);
                            row.error = said.chars().take(200).collect();
                        }
                    }
                }
            }
        }
        self.out.refs.push(row);
        Ok(())
    }

    /// `guarded_fix`: one fixer step; the parts it changed outside the report's PARTS are recorded and put back.
    fn guarded_fix(
        &mut self,
        text: &str,
        report: &Report,
        (model, role): (&str, &str),
    ) -> Flow<Parsed> {
        let before = read_text(&self.synthesis())?;
        let done = self.step(role, model, text, Some(CHEAP))?;
        let after = read_text(&self.synthesis())?;
        let allowed = resolve_parts(&report.parts, &before);
        let found = guard(&self.ctx.mem(), self.topic, (&before, &after), &allowed)?;
        self.out.scope_violations.extend(found.violations);
        self.out.reverted.extend(found.reverted);
        match found.repeated {
            Some(handle) => Err(Halt::Stop(format!(
                "scope guard: part {handle} changed outside the report and cannot be put back (repeated heading)"
            ))),
            None => Ok(done),
        }
    }

    fn delete_only(&mut self, text: &str, second: &Report) -> Flow<()> {
        let (first, again) = (self.work.join("report-1.md"), self.work.join("report-2.md"));
        let text = text.replace(&*first.to_string_lossy(), &again.to_string_lossy()) + DELETE_ONLY;
        self.guarded_fix(&text, second, ("haiku", "deleter"))?;
        self.out.deleted = if second.claims.is_empty() {
            count(&second.unsupported)
        } else {
            second.claims.len()
        };
        Ok(())
    }

    fn fix(&mut self, first: &Report) -> Flow<()> {
        self.out.fixes = 1;
        let report = self.work.join("report-1.md").to_string_lossy().into_owned();
        let text = self.brief("fixer", &[("REPORT_FILE", report)])?;
        let fixed = self.guarded_fix(&text, first, ("haiku", "fixer"))?;
        let scope = scope_text(first, answer_text(&fixed.answer, "strip")?);
        let second = self.check(2, &scope)?;
        self.apply_refs(2, second.as_ref())?;
        match second {
            None => "scoped check report unreadable".clone_into(&mut self.out.why),
            Some(second) if second.unsupported.as_str() != "0" => {
                self.delete_only(&text, &second)?
            }
            Some(_) => {}
        }
        Ok(())
    }

    fn steps(&mut self) -> Flow<()> {
        let first = self.check(1, NOT_GIVEN)?;
        self.apply_refs(1, first.as_ref())?;
        match &first {
            None => "arm checker report unreadable".clone_into(&mut self.out.why),
            Some(report) if report.unsupported.as_str() != "0" => self.fix(report)?,
            Some(_) => {}
        }
        self.out.first = first;
        Ok(())
    }
}

/// `lean_loop`: check, fix, scoped check and delete-only step for the synthesis `s:<topic>` already in the store.
/// Each session's summary is appended to `sessions`; `budget` is what the topic may still spend, shared by every
/// step: none starts when nothing is left, each gets `--max-budget-usd` of what is left, and a session without a
/// result event ends the loop with `why` = the no-cost message.
///
/// # Errors
/// What Python raises past the loop: an unreadable file, a brief left with a placeholder, an odd answer.
pub(super) fn lean_loop(
    ctx: &Context,
    (base, work, topic): (&Path, &Path, &str),
    sessions: &mut Vec<Summary>,
    budget: f64,
) -> Step<Done> {
    let roots = pipeline::session_roots(&ctx.store, &ctx.env, work);
    let mut looping = Loop {
        ctx,
        base,
        work,
        topic,
        sessions,
        budget,
        roots: &roots,
        out: Done::default(),
    };
    match looping.steps() {
        Ok(()) => {}
        Err(Halt::Stop(why)) => looping.out.why = why,
        Err(Halt::Raised(error)) => return Err(error),
    }
    Ok(looping.out)
}

#[cfg(test)]
mod tests {
    use super::refs_total;

    #[test]
    fn the_refs_total_line_is_read_like_the_pattern() {
        assert_eq!(
            refs_total("s:demo: added 2, removed 1, refused 0"),
            Some((2, 1, 0))
        );
        assert_eq!(
            refs_total("s:demo: added 2, removed 1, refused 3  "),
            Some((2, 1, 3))
        );
        assert_eq!(refs_total("s:demo: added 2, removed 1, refused 3x"), None);
        assert_eq!(refs_total("s:: added 2, removed 1, refused 3"), None);
        assert_eq!(refs_total("demo: added 2, removed 1, refused 3"), None);
    }
}
