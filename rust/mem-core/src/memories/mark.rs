//! `mem refute` and `mem forget` (`commands/memory/marks.py::cmd_refute`, `cmd_forget`, `shared.py::_text_change`):
//! mark a memory refuted or forgotten today, with the reason (`--because`) added to its body under a dated
//! heading. The memory, the refusals, the scan of the reason and the order of the writes are the shared
//! handle-based command (`command::act`); here is only what changes in the record.

use super::Memory;
use super::command::Outcome;
use super::command::act::{Call, Command, Effect, Plan, run as act};
use super::command::scope::Naming;
use crate::py::strip;
use crate::yaml::Value;

/// `refute` or `forget`: the status it sets, the key that dates it and the heading of the reason.
struct Mark {
    command: Command,
    status: &'static str,
    heading: &'static str,
    /// `forget` also removes the triage of the lesson (`triage=None, triage_reason=None`).
    clears_triage: bool,
}

const REFUTE: Mark = Mark {
    command: Command {
        name: "refute",
        action: None,
        refuses_moved: true,
        takes_approval: true,
        undoes_failure: false,
        naming: Naming::GlobalFlag,
    },
    status: "refuted",
    heading: "Refuted",
    clears_triage: false,
};

const FORGET: Mark = Mark {
    command: Command {
        name: "forget",
        action: None,
        refuses_moved: true,
        takes_approval: true,
        undoes_failure: false,
        naming: Naming::GlobalFlag,
    },
    status: "forgotten",
    heading: "Forgotten",
    clears_triage: true,
};

/// `_with_note`: the body with a heading line and the text under it added at the end.
pub(super) fn with_note(body: &str, heading: &str, text: &str) -> String {
    let head = body.trim_end_matches('\n');
    let text = strip(text);
    if strip(head).is_empty() {
        format!("{heading}\n{text}\n")
    } else {
        format!("{head}\n\n{heading}\n{text}\n")
    }
}

/// `_text_change`: the log line, then one write that sets the status and its date, drops the triage of a forgotten
/// memory and appends the reason to the body.
fn plan(mark: &Mark, memory: &Memory, because: Option<&str>, today: &str) -> Plan {
    let mut changes = vec![
        (
            "status".to_owned(),
            Some(Value::Str(mark.status.to_owned())),
        ),
        (mark.status.to_owned(), Some(Value::Date(today.to_owned()))),
    ];
    if mark.clears_triage {
        changes.push(("triage".to_owned(), None));
        changes.push(("triage_reason".to_owned(), None));
    }
    if let Some(reason) = because.filter(|text| !strip(text).is_empty()) {
        let heading = format!("{} {today}:", mark.heading);
        changes.push((
            "body".to_owned(),
            Some(Value::Str(with_note(&memory.body, &heading, reason))),
        ));
    }
    Plan {
        effects: vec![
            Effect::LogBefore(mark.command.name),
            Effect::Update(changes),
        ],
        stderr: String::new(),
        notice: String::new(),
        lines: vec![format!("m:{}\t{}", memory.handle, mark.status)],
    }
}

fn run(mark: &Mark, call: &Call) -> Outcome {
    act(call, &mark.command, |memory| {
        Ok(plan(mark, memory, call.because, call.today))
    })
}

/// `mem refute`. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
#[must_use]
pub fn refute(call: &Call) -> Outcome {
    run(&REFUTE, call)
}

/// `mem forget`. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
#[must_use]
pub fn forget(call: &Call) -> Outcome {
    run(&FORGET, call)
}

#[cfg(test)]
mod tests {
    use super::with_note;

    #[test]
    fn the_reason_goes_under_a_heading_at_the_end_of_the_body() {
        assert_eq!(
            with_note("Body.\n\n", "Refuted 2026-12-06:", "  why  "),
            "Body.\n\nRefuted 2026-12-06:\nwhy\n"
        );
        assert_eq!(
            with_note("\n \n", "Forgotten 2026-12-06:", "why"),
            "Forgotten 2026-12-06:\nwhy\n"
        );
        assert_eq!(with_note("", "H:", "x"), "H:\nx\n");
    }
}
