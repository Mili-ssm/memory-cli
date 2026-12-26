//! One topic's pipeline (`_TopicRun`, `run_topic`): the writer session, the loop, the attach step. Its steps put what
//! they learn in the row; a failed step is the row's status, never an error of the run.

use super::lean::{Done, lean_loop};
use super::pipeline::{self, Ask, Context, NOT_GIVEN, read_text};
use super::references::{self, Entries, interrupted, keyboard_interrupt};
use crate::driver::Step;
use crate::driver::mem_child::git_init;
use crate::driver::paths::make_dir;
use crate::driver::session::{answer_text, python_bool};
use mem_core::headless::NO_COST;
use mem_core::py::{self, PyError};
use mem_core::synthesize::summary::Summary;
use mem_core::synthesize::table::MemCheck;
use mem_core::synthesize::topics::{
    ESTIMATE_PER_BACKFILL, TopicRow, attach_lines, count_parts, new_row, part_of, reference_status,
};
use std::fs;
use std::path::{Path, PathBuf};

/// `AGENT`: the writer's system prompt.
const AGENT: &str = "memory:memory-synthesizer";

/// The first 100 characters of a status.
fn clipped(text: &str) -> String {
    text.chars().take(100).collect()
}

/// `f"{type}: {exc}"[:100]`.
fn failure(error: &PyError) -> String {
    clipped(&format!("failed: {}: {}", error.name, error.message))
}

struct Topic<'a> {
    ctx: &'a Context,
    base: PathBuf,
    name: &'a str,
    /// USD still allowed when the topic starts.
    budget: f64,
    row: TopicRow,
    sessions: Vec<Summary>,
    references: bool,
    /// The cost of the reference step, which has no summary of its own.
    ref_cost: f64,
}

impl Topic<'_> {
    fn work(&self) -> PathBuf {
        self.base.join("work")
    }

    fn synthesis(&self) -> PathBuf {
        self.ctx
            .store
            .join("syntheses")
            .join(format!("{}.md", self.name))
    }

    fn left(&self) -> f64 {
        self.budget - self.sessions.iter().fold(0.0, |total, s| total + s.cost)
    }

    fn steps(&mut self) -> Step<()> {
        if self.synthesis().exists() {
            "failed: a synthesis exists already".clone_into(&mut self.row.status);
            return Ok(());
        }
        let Some(answer) = self.write()? else {
            return Ok(());
        };
        if !self.check_and_fix()? {
            return Ok(());
        }
        self.attach(&answer)?;
        self.row.parts = count_parts(&read_text(&self.synthesis())?);
        let checked = self.ctx.mem().call(&["check"])?;
        self.row.mem_check = MemCheck::Exit(checked.code);
        if self.references {
            self.ref_cost = self.add_topic_references()?;
        }
        Ok(())
    }

    /// `add_topic_references`: the reference step after a successful topic, its figures in the row; returns its cost.
    /// A step that did not run or did not finish leaves the topic a pass (`ok, references not added: ...`); the one
    /// failure is a `mem check` that no longer exits 0 after references were written. A success is marked in the done
    /// list as `--backfill` marks it; a failure is not, so a later `--backfill` sends the synthesis.
    fn add_topic_references(&mut self) -> Step<f64> {
        let budget = self.left();
        if budget < ESTIMATE_PER_BACKFILL {
            // a session capped below its usual cost only spends
            "ok, references not added: budget spent".clone_into(&mut self.row.status);
            return Ok(0.0);
        }
        let mut done = Entries::new();
        let root = self.base.join("references");
        let result =
            match references::add_references(self.ctx, (&root, self.name), budget, &mut done) {
                Ok(result) => result,
                Err(error) if interrupted() => return Err(error),
                Err(error) => {
                    self.row.status = clipped(&format!(
                        "ok, references not added: {}: {}",
                        error.error().name,
                        error.error().message
                    ));
                    return Ok(0.0);
                }
            };
        let Some(result) = result else {
            return Ok(0.0);
        };
        self.row.refs = result.applied;
        self.row.refs_refused = result.refused;
        self.row.refs_none = result.none;
        self.row.mem_check = result.mem_check;
        if let Some(status) = reference_status(&result, self.name) {
            self.row.status = status;
        } else if !done.is_empty() {
            self.save_done(&done)?;
        }
        Ok(result.cost)
    }

    /// `_save_done_list`: the references are applied; a list that cannot be saved is only logged, and the next
    /// `--backfill` asks again.
    fn save_done(&self, done: &Entries) -> Step<()> {
        let store = mem_core::files::resolve(&self.ctx.store);
        match references::save_done(&self.ctx.done_file, &store, self.name, done) {
            Ok(()) => Ok(()),
            Err(error) if interrupted() => Err(error),
            Err(error) => self.ctx.log(&format!(
                "{}: done list not saved: {}",
                self.name,
                error.error().message
            )),
        }
    }

    /// `_write`: the writer session; its answer, or `None` when the topic stopped (the status says why).
    fn write(&mut self) -> Step<Option<String>> {
        let remaining = self.left();
        if remaining <= 0.0 {
            "failed: budget spent".clone_into(&mut self.row.status);
            return Ok(None);
        }
        let skill = self.ctx.skill();
        let prompt = format!(
            "Topic: {topic}\nSlug: {topic}\nStore: {}\nWork folder: {}\nThe memory-synthesis skill file: {}",
            self.ctx.store.display(),
            self.work().display(),
            skill
                .as_ref()
                .map_or_else(|| NOT_GIVEN.to_owned(), |path| path.display().to_string()),
            topic = self.name,
        );
        let roots = pipeline::session_roots(&self.ctx.store, &self.ctx.env, &self.work());
        let log = self.base.join("01-writer.jsonl");
        let (done, wall) = pipeline::run_session(
            self.ctx,
            &Ask {
                model: "haiku",
                prompt: &prompt,
                work: &self.work(),
                log: &log,
                effort: Some("high"),
                agent: Some(AGENT),
                max_budget: Some(remaining),
                roots: &roots,
            },
        )?;
        let kept = pipeline::summarize("writer", "haiku", &done, wall)?;
        let ok = kept.ok;
        self.sessions.push(kept);
        let answer = py::strip(answer_text(&done.answer, "strip")?).to_owned();
        self.row.status = if !done.has_result {
            format!("failed: {NO_COST}")
        } else if !ok {
            "failed: writer session".to_owned()
        } else if answer.starts_with("STOP") {
            let first = py::splitlines(&answer).first().copied().unwrap_or_default();
            format!("failed: {}", first.chars().take(80).collect::<String>())
        } else if !self.synthesis().is_file() {
            "failed: no synthesis written".to_owned()
        } else {
            "ok".to_owned()
        };
        Ok((self.row.status == "ok").then_some(answer))
    }

    /// `_check_and_fix`: false when the loop ended the topic (the status says why).
    fn check_and_fix(&mut self) -> Step<bool> {
        let work = self.work();
        let done = lean_loop(
            self.ctx,
            (&self.base, &work, self.name),
            &mut self.sessions,
            self.budget,
        )?;
        self.ctx
            .log(&format!("{}: loop {}", self.name, done.json()))?;
        if !done.why.is_empty() {
            self.row.status = format!("failed: {}", done.why);
            return Ok(false);
        }
        self.apply(&done);
        Ok(true)
    }

    fn apply(&mut self, done: &Done) {
        let first = done
            .first
            .as_ref()
            .map_or(0, |report| report.unsupported.place().unwrap_or(usize::MAX));
        self.row.deleted = done.deleted;
        self.row.reverted = done.reverted.len();
        self.row.fixed = first.saturating_sub(done.deleted);
    }

    /// `_attach`: each note the writer named, attached to its part.
    fn attach(&mut self, answer: &str) -> Step<()> {
        for (rel, target) in attach_lines(answer) {
            if self.attach_one(&rel, &target)? {
                self.row.attached += 1;
            }
        }
        Ok(())
    }

    fn attach_one(&self, rel: &str, target: &str) -> Step<bool> {
        let note = self.ctx.store.join(rel);
        if !note.is_file() {
            self.ctx
                .log(&format!("{}: attach skipped, no note {rel}", self.name))?;
            return Ok(false);
        }
        if let Some(current) = part_of(&read_text(&note)?)
            && !current.starts_with(&format!("{}#", self.name))
        {
            self.ctx.log(&format!(
                "{}: attach skipped, {rel} is part of s:{current}",
                self.name
            ))?;
            return Ok(false);
        }
        let out = self.ctx.mem().call(&["synthesis", "attach", rel, target])?;
        if out.code != 0 {
            self.ctx.log(&format!(
                "{}: attach failed {rel} {target}: {}",
                self.name,
                py::strip(&out.stderr)
            ))?;
        }
        Ok(out.code == 0)
    }

    /// `_close`: the cost, the parts when none were counted, one log line per session.
    fn close(&mut self) -> Step<()> {
        self.row.cost = self.sessions.iter().fold(0.0, |total, s| total + s.cost) + self.ref_cost;
        if self.synthesis().is_file() && self.row.parts == 0 {
            self.row.parts = count_parts(&read_text(&self.synthesis())?);
        }
        for s in &self.sessions {
            self.ctx.log(&format!(
                "{}: {} {} ok={} cost={:.3} wall={:.0}s denied={} tool_errors={}",
                self.name,
                s.role,
                s.model,
                python_bool(s.ok),
                s.cost,
                s.wall,
                s.denied,
                s.tool_errors
            ))?;
        }
        Ok(())
    }
}

/// `run_topic` and `_TopicRun.execute`: the pipeline for one topic; the row never raises for a failed step.
///
/// # Errors
/// What Python lets out of `execute`: the run folder of the topic cannot be made, or `git init` fails, or the log
/// cannot be written.
pub(super) fn run_topic(
    ctx: &Context,
    root: &Path,
    topic: &str,
    (budget, references): (f64, bool),
) -> Step<TopicRow> {
    let base = root.join(topic);
    let work = base.join("work");
    fs::create_dir_all(&base).ok();
    make_dir(&work)?;
    git_init(&work)?;
    let mut run = Topic {
        ctx,
        base,
        name: topic,
        budget,
        row: new_row(topic, "ok"),
        sessions: Vec::new(),
        references,
        ref_cost: 0.0,
    };
    if let Err(error) = run.steps() {
        if interrupted() {
            // not a failure of this topic, and no other topic follows: the run unwinds (Python's `finally` still closes)
            run.close()?;
            return Err(keyboard_interrupt());
        }
        run.row.status = failure(&error.error());
    }
    run.close()?;
    Ok(run.row)
}

#[cfg(test)]
mod tests {
    use mem_core::synthesize::topics::attach_lines;

    #[test]
    fn only_a_knowledge_note_with_a_tab_and_a_part_is_attached() {
        let answer = "Slug: x\nATTACH\nknowledge/a/b.md\ts:x#part-one\nknowledge/a/c.md  s:x#bad\nliterature/z.md\ts:x#p\n";
        assert_eq!(
            attach_lines(answer),
            [("knowledge/a/b.md".to_owned(), "s:x#part-one".to_owned())]
        );
    }
}
