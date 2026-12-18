//! The short answer a run prints and keeps in `report.txt` (`report_text`). Every line of it that a model or a child
//! wrote is shown with its control characters escaped.

use super::memory::Need;
use super::run::Run;
use super::text::{escaped, head};
use mem_core::py;
use mem_core::research::{Command, Failed, Refused};

/// What the steps found, as the report tells it.
pub(super) struct State {
    /// The depth has a web step: the report has its part.
    pub web: bool,
    pub need: Option<Need>,
    pub dropped: Vec<String>,
    pub stopped: Option<String>,
    /// The web session ran (its reply may still have held no usable row).
    pub web_ran: bool,
    /// The verdict session ran and its verdicts were read.
    pub judged: bool,
    pub web_answer: String,
    /// The handles of the notes that went to the web.
    pub sent: Vec<String>,
    pub applied: Vec<Command>,
    pub refused: Vec<Refused>,
    pub failed: Vec<Failed>,
}

impl State {
    pub(super) fn new(web: bool) -> Self {
        Self {
            web,
            need: None,
            dropped: Vec::new(),
            stopped: None,
            web_ran: false,
            judged: false,
            web_answer: String::new(),
            sent: Vec::new(),
            applied: Vec::new(),
            refused: Vec::new(),
            failed: Vec::new(),
        }
    }
}

/// The argument after `flag` in an applied command.
fn after<'a>(command: &'a Command, flag: &str) -> &'a str {
    let args = command.args();
    args.iter()
        .position(|each| each == flag)
        .and_then(|at| args.get(at + 1))
        .map_or("", String::as_str)
}

/// `marks`: the verdict and source of each note a `note confirm` or `note dispute` that was applied marked; a later
/// command for the same note replaces an earlier one.
fn marks(applied: &[Command]) -> Vec<(&str, &'static str, &str)> {
    let mut out: Vec<(&str, &'static str, &str)> = Vec::new();
    for command in applied {
        let args = command.args();
        let verdict = match (
            args.first().map(String::as_str),
            args.get(1).map(String::as_str),
        ) {
            (Some("note"), Some("confirm")) => "confirmed",
            (Some("note"), Some("dispute")) => "contradicted",
            _ => continue,
        };
        let Some(handle) = args.get(2) else { continue };
        let mark = (handle.as_str(), verdict, after(command, "--source"));
        match out.iter_mut().find(|each| each.0 == mark.0) {
            Some(slot) => *slot = mark,
            None => out.push(mark),
        }
    }
    out
}

/// `_unmarked_result`: the result column of a contrasted note that no applied command marked.
fn unmarked_result(state: &State, handle: &str) -> String {
    let why = state
        .refused
        .iter()
        .find(|each| each.row.get("note").and_then(|note| note.as_text()) == Some(handle))
        .map_or("", |each| each.reason.as_str());
    if state
        .failed
        .iter()
        .any(|each| each.args.args().get(2).map(String::as_str) == Some(handle))
    {
        return "failed to write".to_owned();
    }
    if state.judged {
        return if why.is_empty() {
            "no source".to_owned()
        } else {
            format!("no source ({why})")
        };
    }
    (if state.web_ran {
        "not judged"
    } else {
        "not checked"
    })
    .to_owned()
}

/// `_contrast_lines`.
fn contrast_lines(state: &State) -> Vec<String> {
    let mut lines: Vec<String> = [
        "",
        "Contrasted notes",
        "  | note | result | source |",
        "  |---|---|---|",
    ]
    .map(str::to_owned)
    .to_vec();
    let got = marks(&state.applied);
    for handle in &state.sent {
        lines.push(match got.iter().find(|each| each.0 == handle) {
            Some((_, verdict, url)) => format!("  | {handle} | {verdict} | {url} |"),
            None => format!("  | {handle} | {} | |", unmarked_result(state, handle)),
        });
    }
    lines
}

/// `_web_lines`.
fn web_lines(state: &State) -> Vec<String> {
    let mut lines = vec![
        String::new(),
        "From the web (new and unconfirmed)".to_owned(),
    ];
    let findings: Vec<String> = state
        .applied
        .iter()
        .filter(|each| each.args().first().map(String::as_str) == Some("remember"))
        .map(|each| {
            format!(
                "  - {} ({})",
                after(each, "--claim"),
                after(each, "--source")
            )
        })
        .collect();
    if findings.is_empty() {
        lines.push("  nothing added".to_owned());
    }
    lines.extend(findings);
    if !state.web_answer.is_empty() {
        lines.push(format!(
            "  Summary: {}",
            head(&py::squash(&state.web_answer), 1200)
        ));
    }
    if !state.sent.is_empty() {
        lines.extend(contrast_lines(state));
    }
    lines
}

/// `_memory_lines`.
fn memory_lines(need: Option<&Need>) -> Vec<String> {
    let Some(need) = need else {
        return vec![
            "From memory".to_owned(),
            "  (the memory step did not finish)".to_owned(),
        ];
    };
    let covers = if need.covers { "yes" } else { "no" };
    let answer = py::strip(&need.answer);
    vec![
        format!("From memory (covers the question: {covers})"),
        format!(
            "  {}",
            if answer.is_empty() {
                "(nothing)"
            } else {
                answer
            }
        ),
    ]
}

/// `report_text`.
pub(super) fn text(question: &str, run: &Run, state: &State) -> String {
    let mut out = vec![format!("Question: {question}"), String::new()];
    out.extend(memory_lines(state.need.as_ref()));
    if state.web {
        out.extend(web_lines(state));
    }
    if !state.dropped.is_empty() {
        out.extend([String::new(), "Dropped".to_owned()]);
        out.extend(state.dropped.iter().map(|each| format!("  - {each}")));
    }
    if let Some(stopped) = &state.stopped {
        out.extend([String::new(), format!("Stopped: {stopped}")]);
    }
    out.extend([
        String::new(),
        format!(
            "Cost: {:.3} USD of {:.2} ({} sessions). Run folder: {}",
            run.cost,
            run.budget,
            run.sessions(),
            run.folder.display()
        ),
    ]);
    escaped(&out.join("\n"))
}
