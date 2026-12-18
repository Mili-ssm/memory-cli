//! The short answer a run prints and keeps in `report.txt` (`report_text`). Every line of it that a model or a child
//! wrote is shown with its control characters escaped.

use super::memory::Need;
use super::run::Run;
use super::text::escaped;
use mem_core::py;

/// What the steps found, as the report tells it. The second half adds what the web and verdict steps leave.
pub(super) struct State {
    pub need: Option<Need>,
    pub dropped: Vec<String>,
    pub stopped: Option<String>,
}

impl State {
    pub(super) fn new() -> Self {
        Self {
            need: None,
            dropped: Vec::new(),
            stopped: None,
        }
    }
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
