//! The topics run of `mem-synthesize` (`run.py`, `topics.py`): the rows and table of a run, the lines read from
//! `mem curate --notes` and from the writer's answer, and the status after the reference step.

use super::backfill::BackfillRow;
use super::table::{MemCheck, aligned};
use crate::frontmatter;
use crate::py;
use crate::synthesize::sections::is_digit;

/// USD per topic (`ESTIMATE_PER_TOPIC`): 0.25 measured at medium effort, doubled for the owner's high setting.
pub const ESTIMATE_PER_TOPIC: f64 = 0.5;
/// USD per synthesis session (`ESTIMATE_PER_BACKFILL`): measured 0.035 to 0.053 (trial of 2026-11-18).
pub const ESTIMATE_PER_BACKFILL: f64 = 0.05;

/// The header of the topics table (`HEADER`).
pub const HEADER: [&str; 12] = [
    "topic",
    "parts",
    "attached",
    "fixed",
    "deleted",
    "reverted",
    "refs",
    "refused",
    "none",
    "mem check",
    "cost USD",
    "status",
];

/// One topic's row (`new_row`'s dict).
#[derive(Debug, Clone, PartialEq)]
pub struct TopicRow {
    pub topic: String,
    pub parts: usize,
    pub attached: usize,
    pub fixed: usize,
    pub deleted: usize,
    pub reverted: usize,
    pub refs: usize,
    pub refs_refused: usize,
    pub refs_none: usize,
    pub mem_check: MemCheck,
    pub cost: f64,
    pub status: String,
}

/// `new_row`: a row with its counts at zero.
#[must_use]
pub fn new_row(topic: &str, status: &str) -> TopicRow {
    TopicRow {
        topic: topic.to_owned(),
        parts: 0,
        attached: 0,
        fixed: 0,
        deleted: 0,
        reverted: 0,
        refs: 0,
        refs_refused: 0,
        refs_none: 0,
        mem_check: MemCheck::NotRun,
        cost: 0.0,
        status: status.to_owned(),
    }
}

/// The first 100 characters of a status (`[:100]`).
fn clipped(text: &str) -> String {
    text.chars().take(100).collect()
}

/// `_reference_status`: the topic's new status after the reference step, none when the step left it a pass.
#[must_use]
pub fn reference_status(result: &BackfillRow, topic: &str) -> Option<String> {
    if result.applied > 0 && result.mem_check != MemCheck::Exit(0) {
        // the step wrote, and the store no longer checks
        return Some(format!(
            "failed: mem check exit {} after references (undo: mem restore s:{topic})",
            result.mem_check
        ));
    }
    (result.status != "ok").then(|| {
        let why = result
            .status
            .strip_prefix("failed: ")
            .unwrap_or(&result.status);
        clipped(&format!("ok, references not added: {why}"))
    })
}

/// `table`: the rows of a run, aligned.
#[must_use]
pub fn table(rows: &[TopicRow]) -> String {
    let mut lines = vec![HEADER.iter().map(|h| (*h).to_owned()).collect::<Vec<_>>()];
    lines.extend(rows.iter().map(|r| {
        vec![
            r.topic.clone(),
            r.parts.to_string(),
            r.attached.to_string(),
            r.fixed.to_string(),
            r.deleted.to_string(),
            r.reverted.to_string(),
            r.refs.to_string(),
            r.refs_refused.to_string(),
            r.refs_none.to_string(),
            r.mem_check.to_string(),
            format!("{:.3}", r.cost),
            r.status.clone(),
        ]
    }));
    aligned(&lines)
}

/// `_dry_run_line`: what a dry run prints.
#[must_use]
pub fn dry_run_line(topics: &[String], budget: f64, references: bool) -> String {
    let each = ESTIMATE_PER_TOPIC
        + if references {
            ESTIMATE_PER_BACKFILL
        } else {
            0.0
        };
    let step = if references {
        "each ends with a reference step (--no-references skips it); "
    } else {
        "no reference step; "
    };
    format!(
        "mem-synthesize dry run: {} topics: {}; {step}estimated cost {:.2} USD (budget {budget:.2})",
        topics.len(),
        topics.join(", "),
        f64::from(u32::try_from(topics.len()).unwrap_or(u32::MAX)) * each,
    )
}

/// `TOPIC_LINE.match(line)`: `  <topic>  <count> notes`.
fn topic_line(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("  ")?;
    let end = rest.find(py::is_space)?;
    let (topic, rest) = rest.split_at(end);
    let rest = rest.strip_prefix("  ")?;
    let digits = rest.find(|c: char| !is_digit(c))?;
    let tail = rest[digits..].strip_prefix(" notes")?;
    (!topic.is_empty() && digits > 0 && tail.chars().all(py::is_space)).then_some(topic)
}

/// `topics_without_synthesis`: the topic ids listed under "no synthesis" in the output of `mem curate --notes`.
#[must_use]
pub fn topics_without_synthesis(curate_output: &str) -> Vec<String> {
    let mut topics = Vec::new();
    let mut inside = false;
    for line in py::splitlines(curate_output) {
        if !line.is_empty() && !line.starts_with(' ') {
            inside = line.contains("no synthesis");
        } else if inside && let Some(topic) = topic_line(line) {
            topics.push(topic.to_owned());
        }
    }
    topics
}

/// `ATTACH_LINE.match(line)`: `knowledge/<file>.md<TAB>s:<synthesis>#<section>`; the note and the target.
fn attach_line(line: &str) -> Option<(&str, &str)> {
    let (note, rest) = line.split_at(line.find(py::is_space)?);
    let target = rest.strip_prefix('\t')?;
    if !(note.starts_with("knowledge/")
        && note.as_bytes().ends_with(b".md")
        && note.len() > "knowledge/.md".len())
    {
        return None;
    }
    let stop = |c: char| py::is_space(c) || c == '#';
    let body = target.strip_prefix("s:")?;
    let (synthesis, rest) = body.split_at(body.find(stop)?);
    let rest = rest.strip_prefix('#')?;
    let (section, tail) = rest.split_at(rest.find(stop).unwrap_or(rest.len()));
    (!synthesis.is_empty() && !section.is_empty() && tail.chars().all(py::is_space))
        .then(|| (note, &target[..target.len() - tail.len()]))
}

/// `attach_lines`: the (note, target) pairs of the writer's answer lines that name one.
#[must_use]
pub fn attach_lines(answer: &str) -> Vec<(String, String)> {
    py::splitlines(answer)
        .into_iter()
        .filter_map(attach_line)
        .map(|(note, target)| (note.to_owned(), target.to_owned()))
        .collect()
}

/// `part_of`: the `part_of:` value in the frontmatter of a note's text.
#[must_use]
pub fn part_of(note: &str) -> Option<String> {
    let note = py::universal_newlines(note);
    let head = frontmatter::split(&note)?.head();
    head.split('\n').find_map(|line| {
        let rest = line.strip_prefix("part_of: ")?;
        let rest = rest.strip_prefix('"').unwrap_or(rest);
        let end = rest.find(['"', '\n']).unwrap_or(rest.len());
        let (value, tail) = rest.split_at(end);
        let tail = tail.strip_prefix('"').unwrap_or(tail);
        (!value.is_empty() && tail.is_empty()).then(|| value.to_owned())
    })
}

/// `count_parts`: the `## ` headings of a synthesis text other than the summary.
#[must_use]
pub fn count_parts(synthesis: &str) -> usize {
    py::universal_newlines(synthesis)
        .split('\n')
        .filter(|line| {
            line.strip_prefix("## ")
                .is_some_and(|rest| rest != "Summary")
        })
        .count()
}
