//! A write command that names one memory by its handle and changes it by a plan decided beforehand
//! (`commands/memory/shared.py::_act`): the memory of the chosen scope, the refusals, the scan of the reason, the
//! effects in Python's order, the registry refresh of the project and the usage line.
//!
//! Everything the port cannot answer the way Python does is decided before the lock is taken and returns
//! [`Outcome::Defer`], so no lock file or state folder exists; the decision is made again under the lock, as the
//! record may have changed meanwhile, and a refusal is answered there, as Python does.

use super::scope::{self, Scopes};
use super::screen::{Screened, screen};
use super::{
    Outcome, defer, done, in_read_only_store, log_usage_line, refresh_registry, run_locked,
};
use crate::config::Env;
use crate::memories::locations::register;
use crate::memories::{Memory, Scope, UpdateError, log_before, update, writable};
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::path::{Path, PathBuf};

/// What a handle-based command is asked.
pub struct Call<'a> {
    pub env: &'a Env,
    pub cwd: &'a Path,
    /// The store folder (`--root`, `MEM_STORE`, ...) when it is one.
    pub store: Option<&'a Path>,
    /// The handle as typed, with or without `m:`.
    pub handle: &'a str,
    pub is_global: bool,
    /// `--because`: the reason, scanned before it is written.
    pub because: Option<&'a str>,
    /// `--owner-approved`.
    pub approved: bool,
    /// Today as `YYYY-MM-DD`.
    pub today: &'a str,
}

/// One write, in the order Python makes them.
pub(in crate::memories) enum Effect {
    /// `log_before` with this action name.
    LogBefore(&'static str),
    /// `update` with these frontmatter keys (`None` removes the key).
    Update(Vec<(String, Option<Value>)>),
    /// `journal.restore`: the text put back and the log entry with this key marked as used.
    Restore { before: String, key: String },
}

/// What the command does to the memory and prints.
pub(in crate::memories) struct Plan {
    pub(in crate::memories) effects: Vec<Effect>,
    /// What Python prints on stderr before the writes.
    pub(in crate::memories) stderr: String,
    pub(in crate::memories) lines: Vec<String>,
}

/// How a command differs from the others in what `_act` checks.
pub(in crate::memories) struct Command {
    /// The name the usage line carries.
    pub(in crate::memories) name: &'static str,
    /// A dead source of a move is refused (`restore` undoes the move, so it is not).
    pub(in crate::memories) refuses_moved: bool,
    /// `--owner-approved` is an option of the command: the usage line says so.
    pub(in crate::memories) takes_approval: bool,
}

/// Everything decided, nothing written.
struct Decision {
    memory: Memory,
    screened: Screened,
    /// `Err` is the refusal the plan gives: answered after the list of terms is made, as Python's scan comes first.
    plan: Result<Plan, Outcome>,
    registry: Option<register::Planned>,
    root: Option<PathBuf>,
}

/// `_reason_allowed`: no secret in the reason and, for a global memory, no forbidden term.
fn scanned(call: &Call, memory: &Memory) -> Result<Screened, Outcome> {
    let reason: Vec<&str> = call
        .because
        .filter(|text| !text.is_empty())
        .into_iter()
        .collect();
    screen(
        call.env,
        (&reason, &reason),
        memory.kind,
        memory.scope == Scope::Global && !reason.is_empty(),
        call.approved,
    )
}

fn prepare(
    call: &Call,
    command: &Command,
    scopes: &Scopes,
    plan: &impl Fn(&Memory) -> Result<Plan, Outcome>,
) -> Result<Decision, Outcome> {
    let memory = scopes.chosen(call.handle, call.is_global)?;
    if memory.error.is_some() {
        return defer("an unreadable record");
    }
    let path = memory.path.as_deref().unwrap_or(Path::new(""));
    if in_read_only_store(call.store, &[path]) {
        return defer("a record in a read-only store");
    }
    if command.refuses_moved
        && let Some(refused) = scope::moved(memory)
    {
        return Err(refused);
    }
    let screened = scanned(call, memory)?;
    let plan = match plan(memory) {
        Err(outcome @ Outcome::Defer(_)) => return Err(outcome),
        other => other,
    };
    let root = scopes.root.clone();
    let mut registry = None;
    if let Ok(plan) = &plan {
        let rewrites_yaml = plan
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::Update(_)));
        if rewrites_yaml && writable(memory).is_err() {
            return defer("a record whose YAML this port does not write back");
        }
        registry = scope::registry(call.env, root.as_deref(), memory.scope, call.today)?;
    }
    Ok(Decision {
        memory: memory.clone(),
        screened,
        plan,
        registry,
        root,
    })
}

/// The writes of one call, after every decision.
fn apply(call: &Call, command: &Command, decision: Decision) -> Outcome {
    if let Err(outcome) = decision.screened.make_list() {
        return outcome;
    }
    let Decision {
        memory,
        plan,
        registry,
        root,
        ..
    } = decision;
    let plan = match plan {
        Ok(plan) => plan,
        Err(refusal) => return refusal,
    };
    let failed = |message: &str| refusal(&plan.stderr, message);
    let now = usage::utc_stamp(call.env);
    let mut after = memory.clone();
    for effect in &plan.effects {
        let result = match effect {
            Effect::LogBefore(action) => {
                log_before(&after, action, &now).map_err(|error| error.message)
            }
            Effect::Update(changes) => match update(&after, call.today, changes) {
                Ok(updated) => {
                    after = updated;
                    Ok(())
                }
                Err(UpdateError::Python(error)) => Err(error.message),
                Err(error) => Err(error.to_string()),
            },
            Effect::Restore { before, key } => {
                // Python stamps the undo marker with the real clock, whatever `MEM_TEST_CLOCK` pins
                crate::memories::write::restore(&after, before, key, &usage::utc_now())
                    .map_err(|error| error.message)
            }
        };
        if let Err(message) = result {
            return failed(&message);
        }
    }
    if let (Some(root), true) = (&root, registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let mut entry = vec![
        ("cmd", Json::Str(command.name.to_owned())),
        ("scope", Json::Str(memory.scope.name().to_owned())),
    ];
    if command.takes_approval && call.approved {
        entry.push(("owner_approved", Json::Bool(true)));
    }
    log_usage_line(call.store, &entry, call.env, call.cwd);
    done(format!("{}\n", plan.lines.join("\n")), plan.stderr, 0)
}

/// The answer of a plan that refuses: what was printed before, then `mem: <message>` and exit 2.
pub(in crate::memories) fn refusal(stderr: &str, message: &str) -> Outcome {
    done(String::new(), format!("{stderr}mem: {message}\n"), 2)
}

/// Runs the command. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
pub(in crate::memories) fn run(
    call: &Call,
    command: &Command,
    plan: impl Fn(&Memory) -> Result<Plan, Outcome>,
) -> Outcome {
    let decide = || -> Result<Decision, Outcome> {
        prepare(
            call,
            command,
            &scope::load(call.env, call.cwd, call.store)?,
            &plan,
        )
    };
    if let Err(Outcome::Defer(why)) = decide() {
        return Outcome::Defer(why);
    }
    run_locked(call.env, || {
        decide().map(|decision| apply(call, command, decision))
    })
}
