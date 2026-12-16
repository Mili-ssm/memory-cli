//! `mem search-eval` (`commands/read.py` `cmd_search_eval`, `notes/search.py` `eval_rows` and `search_eval`): how well
//! the ranking of `mem search` finds the notes `docs/search-eval.md` expects for its queries. Read only; a file or a
//! store this port does not read as Python does is [`Stop::Unsupported`].

#[cfg(test)]
mod tests;

use super::search::Corpus;
use super::{Filters, Stop};
use crate::files;
use crate::memories::tokenize;
use crate::py;
use std::path::Path;

/// The query table, relative to the store.
pub const EVAL_FILE: &str = "docs/search-eval.md";
/// How many ranked notes count as found.
const LIMIT: usize = 10;
/// Cells of a query row: the query and its expected notes.
const ROW_CELLS: usize = 2;
/// Below these the ranking needs another look (C-6 in `docs/requirements.md`).
const RECALL_TRIGGER: f64 = 0.8;
const MRR_TRIGGER: f64 = 0.6;

/// One query of the table with the notes it expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) line: usize,
    pub(super) query: String,
    pub(super) wanted: Vec<String>,
}

/// What `mem search-eval` prints and returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

/// The target of each `[text](target)` in `cell` (`_MD_LINK`: `\[[^\]]*\]\(([^)\s]+)\)`, leftmost matches that do
/// not overlap).
fn link_targets(cell: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let mut from = 0;
    while let Some(open) = cell[from..].find('[').map(|at| at + from) {
        let found = cell[open + 1..]
            .find(']')
            .map(|at| at + open + 1)
            .and_then(|close| {
                let target = cell[close + 1..].strip_prefix('(')?;
                let end = target.find(|c: char| c == ')' || py::is_space(c))?;
                (end > 0 && target[end..].starts_with(')'))
                    .then(|| (&target[..end], close + 2 + end + 1))
            });
        match found {
            Some((target, next)) => {
                targets.push(target);
                from = next;
            }
            None => from = open + 1,
        }
    }
    targets
}

/// `os.path.normpath(f"docs/{target.split('#')[0]}")` on a POSIX path: no empty or `.` part, `..` cancels the part
/// before it.
fn docs_path(target: &str) -> String {
    let mut parts = vec!["docs"];
    for part in target.split('#').next().unwrap_or_default().split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}

/// `eval_rows`: the rows of the table headed `| Query | Expected notes |`. `None` for a link Python's `normpath`
/// reads differently on Windows (a backslash).
#[must_use]
pub(super) fn rows(text: &str, windows: bool) -> Option<Vec<Row>> {
    let mut found = Vec::new();
    let mut in_table = false;
    for (index, line) in py::splitlines(text).into_iter().enumerate() {
        if !line.trim_start_matches(py::is_space).starts_with('|') {
            in_table = false;
            continue;
        }
        let cells: Vec<&str> = py::strip(line)
            .trim_matches('|')
            .split('|')
            .map(py::strip)
            .collect();
        if cells[0] == "Query" {
            in_table = true;
            continue;
        }
        if !in_table
            || cells.len() != ROW_CELLS
            || cells[0].is_empty()
            || cells[0].chars().all(|c| matches!(c, '-' | ':' | ' '))
        {
            continue;
        }
        let targets = link_targets(cells[1]);
        if windows && targets.iter().any(|target| target.contains('\\')) {
            return None;
        }
        found.push(Row {
            line: index + 1,
            query: cells[0].trim_matches('`').to_owned(),
            wanted: targets.into_iter().map(docs_path).collect(),
        });
    }
    Some(found)
}

/// The counts of `search_eval`: the misses, how many expected notes the top ten held, how many were expected and the
/// sum of their reciprocal ranks.
#[derive(Debug, Clone, PartialEq)]
pub struct Tally {
    pub misses: Vec<String>,
    pub found: usize,
    pub expected: usize,
    pub reciprocal: f64,
}

/// `search_eval` over a corpus of every note.
#[must_use]
pub(super) fn evaluate(corpus: &Corpus, rows: &[Row]) -> Tally {
    let mut tally = Tally {
        misses: Vec::new(),
        found: 0,
        expected: 0,
        reciprocal: 0.0,
    };
    for row in rows {
        let top: Vec<&str> = if tokenize(&row.query).is_empty() {
            Vec::new()
        } else {
            corpus
                .rank(&row.query, LIMIT)
                .iter()
                .map(|hit| hit.note.rel.as_str())
                .collect()
        };
        for rel in &row.wanted {
            tally.expected += 1;
            if let Some(at) = top.iter().position(|top| top == rel) {
                tally.found += 1;
                #[expect(clippy::cast_precision_loss, reason = "a rank under ten")]
                let rank = (at + 1) as f64;
                tally.reciprocal += 1.0 / rank;
            } else {
                tally.misses.push(format!(
                    "{EVAL_FILE}:{}: missed {rel} for \"{}\"",
                    row.line, row.query
                ));
            }
        }
    }
    tally
}

impl Tally {
    /// What `cmd_search_eval` prints once the table is measured; `min` is `--min`, which replaces the triggers.
    #[must_use]
    pub fn report(&self, min: Option<f64>) -> Report {
        #[expect(clippy::cast_precision_loss, reason = "counts of table rows")]
        let (found, expected) = (self.found as f64, self.expected as f64);
        let (recall, mrr) = if self.expected == 0 {
            (1.0, 1.0)
        } else {
            (found / expected, self.reciprocal / expected)
        };
        let stdout = self
            .misses
            .iter()
            .cloned()
            .chain([
                format!("recall@10: {recall:.2} ({}/{})", self.found, self.expected),
                format!("MRR@10: {mrr:.3}"),
            ])
            .fold(String::new(), |mut out, line| {
                out.push_str(&line);
                out.push('\n');
                out
            });
        let breach = min.map_or(recall < RECALL_TRIGGER || mrr < MRR_TRIGGER, |min| {
            recall < min
        });
        let stderr = if breach && min.is_none() {
            format!(
                "search-eval: below the revisit trigger (recall@10 {RECALL_TRIGGER:.2}, MRR@10 {MRR_TRIGGER:.3}): see C-6 in docs/requirements.md\n"
            )
        } else {
            String::new()
        };
        Report {
            stdout,
            stderr,
            code: i32::from(breach),
        }
    }
}

/// How `search_eval` ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Eval {
    /// There is no `docs/search-eval.md`: a note on stderr and exit 0.
    Missing,
    /// The table was measured; the second value holds the skip warnings of the notes.
    Measured(Tally, Vec<String>),
}

/// `search_eval`: reads the table and the notes of `root`.
///
/// # Errors
/// [`Stop::Message`] for a topics file Python rejects (it prints `cannot evaluate search`), [`Stop::Unsupported`]
/// for what Python must judge: a table that cannot be read as Python reads it, a store content the loaders do not
/// support.
pub fn search_eval(root: &Path) -> Result<Eval, Stop> {
    let path = root.join(EVAL_FILE);
    if files::stat_raises(&path) {
        return Err(Stop::Unsupported);
    }
    if !files::is_file(&path) {
        return Ok(Eval::Missing);
    }
    let text = std::fs::read(&path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or(Stop::Unsupported)?;
    let rows = rows(&py::universal_newlines(&text), cfg!(windows)).ok_or(Stop::Unsupported)?;
    let (corpus, warnings) = Corpus::build(root, &Filters::default())?;
    Ok(Eval::Measured(evaluate(&corpus, &rows), warnings))
}
