//! The verdicts of the web step as `mem` calls (`plan_commands`) and what `apply` records of running them. Nothing
//! here runs a process: [`plan_commands`] gives [`Command`]s, and [`Plan::run`] hands each to the caller, which runs
//! it through [`mem_argv`] and answers with its [`CommandResult`].
//!
//! Text from the web is data: it is one argument, never a command name or an option, and a value that starts with
//! `-` refuses its row. What is stored is stricter than Python lets it be: no control, bidirectional or invisible
//! character, a claim and a fact of at most [`MAX_TEXT`] characters, a fact that its quote covers as a finding's
//! claim must, the URL without its fragment, at most [`MAX_COMMANDS`] commands, and a dispute only with two accepted
//! sources on two hosts.

use super::chars::stored_problem;
use super::finding::finding_problem;
use super::gate::WebInput;
use super::items::Item;
use super::rows::{Checked, Entry, SourceKind, Stance};
use super::text::{MIN_QUOTE, normalize};
use super::url;
use crate::py;
use crate::py::json::value::PyValue;
use std::collections::{HashMap, HashSet};

/// The most characters of a stored claim or fact.
pub const MAX_TEXT: usize = 500;
/// The most commands one run applies; the rest is reported as left out.
pub const MAX_COMMANDS: usize = 20;
/// The most characters of a quote: a longer one could carry a whole page, or hide what the stored text leaves out.
pub const MAX_QUOTE: usize = 1000;

const ONE_SOURCE: &str = "downgraded to no source: a dispute needs two accepted sources on two different hosts, and this note has one";
const QUOTE_OFF_PAGE: &str =
    "the quote is not on the fetched page word for word (or is shorter than 20 characters)";
const QUOTE_TOO_LONG: &str = "the quote is over 1000 characters";
/// Stricter than Python: a character this build cannot normalise as Python does.
const QUOTE_UNJUDGED: &str = "the quote cannot be compared with the page here (a character this build reads differently from Python)";

/// One `mem` call (the arguments after the program). Only the plan makes one, so a command is always a checked row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command(Vec<String>);

impl Command {
    #[must_use]
    pub fn args(&self) -> &[String] {
        &self.0
    }
}

/// The commands kept, the rows refused with their reason, and the commands left out for the limit of the run.
#[derive(Debug, Clone, PartialEq)]
#[must_use]
pub struct Plan {
    pub commands: Vec<Command>,
    pub refused: Vec<Refused>,
    pub left_out: Vec<Command>,
}

/// A verdict or finding row that is not applied. A weak contradiction reads `downgraded to no source: ...`.
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
    pub row: PyValue,
    pub reason: String,
}

/// A dispute that was planned: its row, its note and the host of its source.
struct Dispute {
    command: Command,
    row: PyValue,
    note: String,
    site: Option<String>,
}

/// `_Planner`: the state of one `plan_commands` run.
struct Planner<'a> {
    entries: &'a [Entry],
    pages: HashMap<&'a str, &'a str>,
    sent: HashSet<&'a str>,
    commands: Vec<Command>,
    disputes: Vec<Dispute>,
    refused: Vec<Refused>,
    /// url to its page, normalized once
    normalized: HashMap<String, Option<String>>,
}

fn dash<'a>(values: impl IntoIterator<Item = &'a str>) -> bool {
    values.into_iter().any(|v| v.starts_with('-'))
}

fn stored_problems<'a>(values: impl IntoIterator<Item = &'a str>) -> Option<String> {
    values
        .into_iter()
        .find_map(stored_problem)
        .map(str::to_owned)
}

fn text_too_long(value: &str, name: &str) -> Option<String> {
    (value.chars().count() > MAX_TEXT).then(|| format!("the {name} is over {MAX_TEXT} characters"))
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
        if quote.chars().count() > MAX_QUOTE {
            return Err(QUOTE_TOO_LONG);
        }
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
        if dash([note, fact, url, quote]) {
            return Some("a value starts with '-'".to_owned());
        }
        stored_problems([note, fact, url, quote])
            .or_else(|| text_too_long(fact, "fact"))
            .or_else(|| finding_problem(fact, quote).map(|why| format!("the fact: {why}")))
            .or_else(|| url::stored(url).err().map(str::to_owned))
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
        let url = url::stored(&get("url"))
            .expect("the URL was checked")
            .to_owned();
        let command = Command(vec![
            "note".to_owned(),
            verb.to_owned(),
            get("note"),
            "--fact".to_owned(),
            get("fact"),
            "--source".to_owned(),
            url.clone(),
            "--quote".to_owned(),
            get("quote"),
        ]);
        if verb == "dispute" {
            self.disputes.push(Dispute {
                command,
                row: row.clone(),
                note: get("note"),
                site: url::site(&url),
            });
        } else {
            self.commands.push(command);
        }
    }

    /// The disputes that stand: a note needs two accepted rows on two different hosts, else its rows are refused.
    /// They come after the confirmations, in the order of their rows.
    fn settle_disputes(&mut self) {
        let disputes = std::mem::take(&mut self.disputes);
        let hosts = |note: &str| -> HashSet<&str> {
            disputes
                .iter()
                .filter(|d| d.note == note)
                .filter_map(|d| d.site.as_deref())
                .collect()
        };
        let standing: Vec<bool> = disputes.iter().map(|d| hosts(&d.note).len() >= 2).collect();
        let mut refused = Vec::new();
        for (dispute, stands) in disputes.iter().zip(standing) {
            if stands {
                self.commands.push(dispute.command.clone());
            } else {
                refused.push((dispute.row.clone(), ONE_SOURCE));
            }
        }
        for (row, why) in refused {
            self.refuse(&row, why);
        }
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
        if dash([claim, url]) {
            return Some("a value starts with '-'".to_owned());
        }
        stored_problems([claim, url])
            .or_else(|| text_too_long(claim, "claim"))
            .or_else(|| url::stored(url).err().map(str::to_owned))
    }

    /// `finding`: plan the command of a finding row, or refuse it.
    fn finding(&mut self, row: &PyValue) {
        if let Some(reason) = self.finding_problem(row) {
            return self.refuse(row, reason);
        }
        let get = |key| text_of(row, key).unwrap_or_default().to_owned();
        let url = url::stored(&get("url"))
            .expect("the URL was checked")
            .to_owned();
        self.commands.push(Command(
            [
                "remember", "--global", "--kind", "finding", "--origin", "web", "--source",
            ]
            .map(str::to_owned)
            .into_iter()
            .chain([url, "--claim".to_owned(), get("claim")])
            .collect(),
        ));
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

/// The handles that went to the web as claims.
fn sent(web: &WebInput) -> HashSet<&str> {
    web.items
        .iter()
        .filter_map(|item| match item {
            Item::Claim { handle, .. } => Some(handle.as_str()),
            Item::Question { .. } => None,
        })
        .collect()
}

/// `plan_commands`: the commands for a parsed `verdicts.json`. `checked` is what `check_rows` kept and `web` what
/// went to the web. A row is kept only when its URL was returned by the web step for that item with the matching
/// stance and its quote is on the text fetched for that URL word for word. Every value is one argument; a value that
/// starts with `-` refuses its row. At most [`MAX_COMMANDS`] different commands are kept, the rest is `left_out`.
pub fn plan_commands(verdicts: &PyValue, checked: &Checked, web: &WebInput) -> Plan {
    let mut planner = Planner {
        entries: &checked.entries,
        pages: checked
            .pages
            .iter()
            .map(|(u, t)| (u.as_str(), t.as_str()))
            .collect(),
        sent: sent(web),
        commands: Vec::new(),
        disputes: Vec::new(),
        refused: Vec::new(),
        normalized: HashMap::new(),
    };
    planner.rows(verdicts.get("notes"), Planner::note);
    planner.settle_disputes();
    planner.rows(verdicts.get("findings"), Planner::finding);
    let mut kept: Vec<Command> = Vec::new();
    for command in planner.commands {
        if !kept.contains(&command) {
            kept.push(command);
        }
    }
    let left_out = kept.split_off(kept.len().min(MAX_COMMANDS));
    Plan {
        commands: kept,
        refused: planner.refused,
        left_out,
    }
}

/// The argument list that runs one planned command through `mem` (no shell): the program and its leading words
/// (`prefix`), `--root <root>` when the store is named, then the command.
#[must_use]
pub fn mem_argv(prefix: &[String], root: Option<&str>, command: &Command) -> Vec<String> {
    let mut argv = prefix.to_vec();
    if let Some(root) = root {
        argv.extend(["--root".to_owned(), root.to_owned()]);
    }
    argv.extend_from_slice(command.args());
    argv
}

/// How one `mem` call ended: its exit code and what it said on standard error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub code: i32,
    pub stderr: String,
}

impl CommandResult {
    /// The call ran to its end; `code` is `None` when no exit code came back (a signal ended it), which is a failure.
    #[must_use]
    pub fn finished(code: Option<i32>, stderr: &str) -> Self {
        let stderr = py::strip(stderr);
        match code {
            Some(code) => Self {
                code,
                stderr: stderr.to_owned(),
            },
            None => Self::not_run("Killed", &format!("ended without an exit code {stderr}")),
        }
    }

    /// The call did not run or did not end (`code` -1, the reason as `Kind: message`).
    #[must_use]
    pub fn not_run(kind: &str, message: &str) -> Self {
        Self {
            code: -1,
            stderr: format!("{kind}: {}", py::strip(message)),
        }
    }
}

/// A command that did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub args: Command,
    pub code: i32,
    pub stderr: String,
}

/// What `apply` records: the commands that succeeded, the rows refused, the commands that failed and the commands
/// left out for the limit of the run.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub applied: Vec<Command>,
    pub refused: Vec<Refused>,
    pub failed: Vec<Failed>,
    pub left_out: Vec<Command>,
}

impl Plan {
    /// Runs the commands in order through `run_one` and reports. A command counts as applied only when `run_one`
    /// answered exit code 0 for it: pairing each command with its own result leaves no way to record one that was not
    /// seen to succeed.
    pub fn run(self, mut run_one: impl FnMut(&Command) -> CommandResult) -> Report {
        let mut report = Report {
            applied: Vec::new(),
            refused: self.refused,
            failed: Vec::new(),
            left_out: self.left_out,
        };
        for args in self.commands {
            let result = run_one(&args);
            if result.code == 0 {
                report.applied.push(args);
            } else {
                report.failed.push(Failed {
                    args,
                    code: result.code,
                    stderr: result.stderr,
                });
            }
        }
        report
    }
}

#[cfg(test)]
mod tests;
