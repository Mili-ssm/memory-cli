//! `mem triage hold|accept|reject` (`commands/memory/pairs.py::cmd_triage`, `_triage_hold`, `_triage_decide`):
//! decide what a general lesson that left quarantine becomes. The memory, the refusals, the scan of the reason and
//! the order of the writes are the shared handle-based command (`command::act`); here is only what changes in the
//! record.
//!
//! `hold` and `accept` are native. `reject` unlinks the project records of every counted project before it retires
//! the lesson (a read of the registry and of each project's folder, and a partial failure Python words by what was
//! done so far), so a reject that would write goes to Python; one it refuses is answered here.

use super::command::act::{Call, Command, Effect, Plan, run as act};
use super::command::scope::Naming;
use super::command::{Outcome, done, refuse, run_locked};
use super::model::TRIAGE_REASON_LIMIT;
use super::sightings::{got_worse, quarantined};
use super::{Memory, valid_triage_reason};
use crate::py::squash;
use crate::yaml::Value;

/// The triage verb of the call.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Hold,
    Accept,
    Reject,
}

impl Verb {
    fn command(self) -> Command {
        let name = match self {
            Self::Hold => "triage-hold",
            Self::Accept => "triage-accept",
            Self::Reject => "triage-reject",
        };
        Command {
            name,
            action: None,
            refuses_moved: true,
            takes_approval: false,
            undoes_failure: false,
            naming: Naming::Plain,
        }
    }
}

/// `_triage_hold`: the log line, then the lesson set to await triage with the reason.
fn hold(memory: &Memory, because: &str) -> Result<Plan, Outcome> {
    if memory.status != "active" {
        return Err(refuse(&format!(
            "m:{} is {}: only an active lesson can be held",
            memory.handle, memory.status
        )));
    }
    if quarantined(memory) {
        return Err(refuse(&format!(
            "m:{} is in quarantine: it is not shown anyway until corroborated",
            memory.handle
        )));
    }
    Ok(plan(
        memory,
        vec![
            ("triage".to_owned(), Some(Value::Str("pending".to_owned()))),
            (
                "triage_reason".to_owned(),
                Some(Value::Str(because.to_owned())),
            ),
        ],
        "held",
    ))
}

/// `_triage_refuse_unawaited`: why a lesson that is not awaiting triage cannot be decided.
fn unawaited(memory: &Memory) -> Outcome {
    if quarantined(memory) {
        return refuse(&format!(
            "m:{} is still in quarantine: it leaves quarantine when seen in a second project or confirmed with mem confirm --by-owner",
            memory.handle
        ));
    }
    refuse(&format!(
        "m:{} was already accepted or never awaited triage",
        memory.handle
    ))
}

fn plan(memory: &Memory, changes: Vec<(String, Option<Value>)>, said: &str) -> Plan {
    Plan {
        effects: vec![Effect::LogBefore("triage"), Effect::Update(changes)],
        stderr: String::new(),
        notice: String::new(),
        lines: vec![format!("m:{}\t{said}", memory.handle)],
    }
}

/// `_triage_decide` for `accept` and `reject` of an active lesson, after the `--project-scope` check.
fn decide(verb: Verb, memory: &Memory, today: &str) -> Result<Plan, Outcome> {
    if memory.status != "active" {
        return Err(refuse(&format!(
            "m:{} is {}: only an active general lesson awaits triage",
            memory.handle, memory.status
        )));
    }
    if verb == Verb::Accept && memory.triage != Some("pending") && got_worse(memory) {
        return Ok(plan(
            memory,
            vec![("reviewed".to_owned(), Some(Value::Date(today.to_owned())))],
            "kept as worded",
        ));
    }
    if memory.triage != Some("pending") {
        return Err(unawaited(memory));
    }
    if verb == Verb::Reject {
        return Err(Outcome::unported(
            "a reject unlinks the project records of every counted project",
        ));
    }
    Ok(plan(
        memory,
        vec![
            ("triage".to_owned(), None),
            ("triage_reason".to_owned(), None),
        ],
        "accepted",
    ))
}

/// `mem triage`. For `Hold`, `call.because` is the reason as typed; `call.is_global` is false for
/// `--project-scope` (accept and reject only). Nothing is written, and no lock is taken, when the answer is
/// [`Outcome::Defer`].
#[must_use]
pub fn triage(verb: Verb, call: &Call) -> Outcome {
    let command = verb.command();
    if verb == Verb::Hold {
        let reason = squash(call.because.unwrap_or(""));
        if reason.is_empty() || !valid_triage_reason(&reason) {
            // `cmd_triage` refuses under the write lock, before it looks at any memory
            let message = format!(
                "hold needs --because, one line of at most {TRIAGE_REASON_LIMIT} characters."
            );
            return run_locked(call.env, || {
                Ok(done(String::new(), format!("mem: {message}\n"), 2))
            });
        }
        let held = Call {
            because: Some(&reason),
            ..*call
        };
        return act(&held, &command, |memory| hold(memory, &reason));
    }
    act(call, &command, |memory| {
        if !call.is_global && memory.scope != super::Scope::Project {
            // the lookup falls back to the global scope
            return Err(refuse(&format!("no memory named m:{}", memory.handle)));
        }
        decide(verb, memory, call.today)
    })
}
