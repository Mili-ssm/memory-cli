//! The verdicts of the web step as `mem` calls (`plan_commands`) and what `apply` records of running them. Nothing
//! here runs a process: [`plan_commands`] gives argument lists, the caller runs each through [`mem_argv`] and hands
//! the results to [`apply_report`].
//!
//! Text from the web is data: it is one argument, never a command name or an option, and a value that starts with
//! `-` refuses its row.

use super::finding::finding_problem;
use super::rows::{Entry, SourceKind, Stance};
use super::text::{MIN_QUOTE, normalize};
use crate::py;
use crate::py::json::value::PyValue;
use std::collections::{HashMap, HashSet};

const QUOTE_OFF_PAGE: &str =
    "the quote is not on the fetched page word for word (or is shorter than 20 characters)";
/// Stricter than Python: a character this build cannot normalise as Python does.
const QUOTE_UNJUDGED: &str = "the quote cannot be compared with the page here (a character this build reads differently from Python)";

/// The commands kept (the arguments after the program) and the rows refused with their reason.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub commands: Vec<Vec<String>>,
    pub refused: Vec<Refused>,
}

/// A verdict or finding row that is not applied. A weak contradiction reads `downgraded to no source: ...`.
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
    pub row: PyValue,
    pub reason: String,
}

/// `_Planner`: the state of one `plan_commands` run.
struct Planner<'a> {
    entries: &'a [Entry],
    pages: HashMap<&'a str, &'a str>,
    sent: HashSet<&'a str>,
    commands: Vec<Vec<String>>,
    refused: Vec<Refused>,
    /// url to its page, normalized once
    normalized: HashMap<String, Option<String>>,
}

fn dash<'a>(values: impl IntoIterator<Item = &'a str>) -> bool {
    values.into_iter().any(|v| v.starts_with('-'))
}

fn text_of<'a>(row: &'a PyValue, key: &str) -> Option<&'a str> {
    row.get(key).and_then(PyValue::as_text)
}

impl Planner<'_> {
    fn refuse(&mut self, row: &PyValue, reason: impl Into<String>) {
        self.refused.push(Refused {
            row: row.clone(),
            reason: reason.into(),
        });
    }

    /// `on_page`: the quote, at least 20 characters long once normalized, occurs word for word in the page fetched
    /// for `url`. `Err` is the reason it does not.
    fn on_page(&mut self, quote: Option<&PyValue>, url: &str) -> Result<(), &'static str> {
        let Some(quote) = quote.and_then(PyValue::as_text) else {
            return Err(QUOTE_OFF_PAGE);
        };
        if !self.normalized.contains_key(url) {
            let page = normalize(self.pages.get(url).copied().unwrap_or("")).ok();
            self.normalized.insert(url.to_owned(), page);
        }
        let page = self.normalized[url].clone();
        let (Some(page), Ok(wanted)) = (page, normalize(quote)) else {
            return Err(QUOTE_UNJUDGED);
        };
        if wanted.chars().count() >= MIN_QUOTE && page.contains(&wanted) {
            Ok(())
        } else {
            Err(QUOTE_OFF_PAGE)
        }
    }

    fn verdict_problem(&self, row: &PyValue) -> Option<&'static str> {
        if !text_of(row, "note").is_some_and(|note| self.sent.contains(note)) {
            return Some("note was not sent to the web");
        }
        match text_of(row, "verdict") {
            Some("confirmed" | "contradicted" | "no source") => None,
            _ => Some("unknown verdict"),
        }
    }

    fn source_problem(&self, row: &PyValue) -> Option<String> {
        let verdict = text_of(row, "verdict");
        let stance = if verdict == Some("confirmed") {
            Stance::Supports
        } else {
            Stance::Contradicts
        };
        let name = if stance == Stance::Supports {
            "supports"
        } else {
            "contradicts"
        };
        let (note, url) = (text_of(row, "note"), text_of(row, "url"));
        let matching: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| {
                Some(e.item.as_str()) == note && Some(e.url.as_str()) == url && e.stance == stance
            })
            .collect();
        if url.is_none() || matching.is_empty() {
            return Some(format!(
                "the web step gave no {name} URL like this one for the note"
            ));
        }
        if verdict == Some("contradicted")
            && !matching
                .iter()
                .any(|e| matches!(e.source_kind, SourceKind::Official | SourceKind::Paper))
        {
            return Some(
                "downgraded to no source: the source is neither official nor a paper".to_owned(),
            );
        }
        None
    }

    fn text_problem(&mut self, row: &PyValue) -> Option<String> {
        let (Some(note), Some(url)) = (text_of(row, "note"), text_of(row, "url")) else {
            return Some("bad shape".to_owned());
        };
        if let Err(reason) = self.on_page(row.get("quote"), url) {
            return Some(reason.to_owned());
        }
        let fact = text_of(row, "fact").filter(|f| !py::strip(f).is_empty());
        let Some(fact) = fact else {
            return Some("the fact is empty".to_owned());
        };
        let quote = text_of(row, "quote").unwrap_or_default();
        dash([note, fact, url, quote]).then(|| "a value starts with '-'".to_owned())
    }

    fn note_problem(&mut self, row: &PyValue) -> Option<String> {
        if let Some(reason) = self.verdict_problem(row) {
            return Some(reason.to_owned());
        }
        if text_of(row, "verdict") == Some("no source") {
            return None;
        }
        self.source_problem(row).or_else(|| self.text_problem(row))
    }

    /// `note`: plan the command of a note row, or refuse it; a `no source` verdict plans nothing.
    fn note(&mut self, row: &PyValue) {
        if let Some(reason) = self.note_problem(row) {
            return self.refuse(row, reason);
        }
        let verb = match text_of(row, "verdict") {
            Some("confirmed") => "confirm",
            Some("contradicted") => "dispute",
            _ => return,
        };
        let get = |key| text_of(row, key).unwrap_or_default().to_owned();
        self.commands.push(vec![
            "note".to_owned(),
            verb.to_owned(),
            get("note"),
            "--fact".to_owned(),
            get("fact"),
            "--source".to_owned(),
            get("url"),
            "--quote".to_owned(),
            get("quote"),
        ]);
    }

    fn finding_problem(&mut self, row: &PyValue) -> Option<String> {
        let Some(claim) = text_of(row, "claim").filter(|c| !py::strip(c).is_empty()) else {
            return Some("the claim is empty".to_owned());
        };
        let url = text_of(row, "url").filter(|url| {
            self.entries
                .iter()
                .any(|e| e.url == *url && e.stance == Stance::Supports)
        });
        let Some(url) = url else {
            return Some("the web step gave no supporting URL like this one".to_owned());
        };
        if let Err(reason) = self.on_page(row.get("quote"), url) {
            return Some(reason.to_owned());
        }
        let quote = text_of(row, "quote").unwrap_or_default();
        if let Some(why) = finding_problem(claim, quote) {
            return Some(why.to_owned());
        }
        dash([claim, url]).then(|| "a value starts with '-'".to_owned())
    }

    /// `finding`: plan the command of a finding row, or refuse it.
    fn finding(&mut self, row: &PyValue) {
        if let Some(reason) = self.finding_problem(row) {
            return self.refuse(row, reason);
        }
        let get = |key| text_of(row, key).unwrap_or_default().to_owned();
        self.commands.push(
            [
                "remember", "--global", "--kind", "finding", "--origin", "web", "--source",
            ]
            .map(str::to_owned)
            .into_iter()
            .chain([get("url"), "--claim".to_owned(), get("claim")])
            .collect(),
        );
    }

    fn rows(&mut self, rows: Option<&PyValue>, plan_row: fn(&mut Self, &PyValue)) {
        let Some(PyValue::List(rows)) = rows else {
            return;
        };
        for row in rows {
            if matches!(row, PyValue::Dict(_)) {
                plan_row(self, row);
            } else {
                self.refuse(row, "bad shape");
            }
        }
    }
}

/// `plan_commands`: the commands for a parsed `verdicts.json`. `entries` and `pages` are what `check_rows` kept;
/// `sent` holds the handles that went to the web. A row is kept only when its URL was returned by the web step for
/// that item with the matching stance and its quote is on the text fetched for that URL word for word. Every value
/// is one argument; a value that starts with `-` refuses its row.
#[must_use]
pub fn plan_commands(
    verdicts: &PyValue,
    entries: &[Entry],
    pages: &[(String, String)],
    sent: &[String],
) -> Plan {
    let mut planner = Planner {
        entries,
        pages: pages
            .iter()
            .map(|(u, t)| (u.as_str(), t.as_str()))
            .collect(),
        sent: sent.iter().map(String::as_str).collect(),
        commands: Vec::new(),
        refused: Vec::new(),
        normalized: HashMap::new(),
    };
    planner.rows(verdicts.get("notes"), Planner::note);
    planner.rows(verdicts.get("findings"), Planner::finding);
    Plan {
        commands: planner.commands,
        refused: planner.refused,
    }
}

/// The argument list that runs one planned command through `mem` (no shell): the program and its leading words
/// (`prefix`), `--root <root>` when the store is named, then the command.
#[must_use]
pub fn mem_argv(prefix: &[String], root: Option<&str>, command: &[String]) -> Vec<String> {
    let mut argv = prefix.to_vec();
    if let Some(root) = root {
        argv.extend(["--root".to_owned(), root.to_owned()]);
    }
    argv.extend_from_slice(command);
    argv
}

/// How one `mem` call ended: its exit code and what it said on standard error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub code: i32,
    pub stderr: String,
}

impl CommandResult {
    /// The call ran to its end.
    #[must_use]
    pub fn finished(code: i32, stderr: &str) -> Self {
        Self {
            code,
            stderr: py::strip(stderr).to_owned(),
        }
    }

    /// The call did not run or did not end (`code` -1, the reason as `Kind: message`).
    #[must_use]
    pub fn not_run(kind: &str, message: &str) -> Self {
        Self {
            code: -1,
            stderr: format!("{kind}: {message}"),
        }
    }
}

/// A command that did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub args: Vec<String>,
    pub code: i32,
    pub stderr: String,
}

/// What `apply` records: the commands that succeeded, the rows refused and the commands that failed.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub applied: Vec<Vec<String>>,
    pub refused: Vec<Refused>,
    pub failed: Vec<Failed>,
}

/// The report of a plan whose commands were run in order, `results[i]` for `plan.commands[i]`. A command without a
/// result counts as failed: nothing is recorded as applied that was not seen to succeed.
#[must_use]
pub fn apply_report(plan: Plan, results: &[CommandResult]) -> Report {
    let mut report = Report {
        applied: Vec::new(),
        refused: plan.refused,
        failed: Vec::new(),
    };
    for (index, args) in plan.commands.into_iter().enumerate() {
        match results.get(index) {
            Some(result) if result.code == 0 => report.applied.push(args),
            Some(result) => report.failed.push(Failed {
                args,
                code: result.code,
                stderr: result.stderr.clone(),
            }),
            None => report.failed.push(Failed {
                args,
                code: -1,
                stderr: "not run".to_owned(),
            }),
        }
    }
    report
}
