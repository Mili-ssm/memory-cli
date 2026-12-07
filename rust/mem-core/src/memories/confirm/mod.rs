//! `mem confirm` and `mem observe` (`commands/memory/marks.py::cmd_confirm` through `_confirm_apply`,
//! `commands/memory/shared.py::_act`, `memories/write.py::observe`): count one more observation of a memory, renew
//! its end date by the lifetime of its kind and say so; with `--by-owner` the owner vouches for a transcript
//! lesson; with `--until` or `--for` a date chosen by hand; with `--source` and `--note` a source and a line added.
//!
//! The command runs in Python's order: the write lock, the memories of the project and of the global scope, the
//! refusals, the scan of the note, the option checks, the log line, the writes, the registry refresh of the
//! project, the usage line. Everything the port cannot answer the way Python does (a handle that is not in the
//! chosen scope, so parents and children must be read, an unreadable record, settings Python would complain
//! about, a registry it cannot write back, a note a scan refuses or cannot vouch for, a source on a transcript
//! lesson) is decided before the lock is taken and returns [`Outcome::Defer`], so the caller hands the whole
//! command to Python and no lock file or state folder exists. The decision is made again under the lock: what
//! another writer changed meanwhile is read, and a refusal is answered there, as Python does.

mod options;
mod plan;

use super::command::lifetimes::load_for;
use super::command::screen::{Screened, screen};
use super::command::{
    Outcome, defer, done, in_read_only_store, log_usage_line, plan_registry, refresh_registry,
    refuse, run_locked,
};
use super::{Memory, Scope, UpdateError, load_memories, log_before, update, writable};
use crate::config::Env;
use crate::memories::locations::register;
use crate::memories::search::Folders;
use crate::usage::{self, Json};
use plan::{Plan, Report, manual_end_note, plan};
use std::path::{Path, PathBuf};

pub use options::Options;

/// What the command is asked.
pub struct Call<'a> {
    pub env: &'a Env,
    pub cwd: &'a Path,
    /// The store folder (`--root`, `MEM_STORE`, ...) when it is one.
    pub store: Option<&'a Path>,
    /// `confirm` or `observe`: the word the usage line names.
    pub command: &'a str,
    /// The handle as typed, with or without `m:`.
    pub handle: &'a str,
    pub is_global: bool,
    pub options: Options<'a>,
    /// Today as `YYYY-MM-DD`.
    pub today: &'a str,
}

/// The memory the call names in the chosen scope; `Defer` for everything Python words differently (a handle in
/// no chosen scope: the parents and children are asked, a global one without `--global`: the parents are asked).
fn chosen<'a>(
    call: &Call,
    project: &'a [Memory],
    global: &'a [Memory],
) -> Result<&'a Memory, Outcome> {
    let name = call.handle.strip_prefix("m:").unwrap_or(call.handle);
    let scope = if call.is_global { global } else { project };
    match scope.iter().rev().find(|m| m.handle == name) {
        Some(memory) => Ok(memory),
        None => defer("the handle is not in the chosen scope"),
    }
}

/// The registry write after the command, as `_act` does for a project memory: `Ok(None)` when none is made.
fn registry(
    call: &Call,
    root: Option<&Path>,
    scope: Scope,
) -> Result<Option<register::Planned>, Outcome> {
    let Some(root) = root.filter(|_| scope == Scope::Project) else {
        return Ok(None);
    };
    plan_registry(call.env, root, call.today)
}

/// `_reason_allowed` for `--note`: no secret in it and, for a global memory, no forbidden term. A text that is
/// clean is the only answer; the list is made by [`Screened::make_list`] when the command goes on.
fn scanned(call: &Call, memory: &Memory) -> Result<Screened, Outcome> {
    let note: Vec<&str> = call
        .options
        .note
        .filter(|n| !n.is_empty())
        .into_iter()
        .collect();
    screen(
        call.env,
        (&note, &note),
        memory.kind,
        memory.scope == "global" && !note.is_empty(),
        false,
    )
}

/// Everything decided, nothing written.
struct Decision {
    memory: Memory,
    screened: Screened,
    /// The plan, or the refusal Python gives once the note is clean.
    verdict: Result<Plan, Outcome>,
    registry: Option<register::Planned>,
    root: Option<PathBuf>,
}

fn prepare(
    call: &Call,
    folders: &Folders,
    project: &[Memory],
    global: &[Memory],
    root: Option<PathBuf>,
) -> Result<Decision, Outcome> {
    let memory = chosen(call, project, global)?;
    if memory.error.is_some() {
        return defer("an unreadable record");
    }
    let path = memory.path.as_deref().unwrap_or(Path::new(""));
    if in_read_only_store(call.store, &[path]) {
        return defer("a record in a read-only store");
    }
    if let Some(refused) = moved(memory) {
        return Err(refused);
    }
    let screened = scanned(call, memory)?;
    let scope = if memory.scope == "project" {
        Scope::Project
    } else {
        Scope::Global
    };
    if writable(memory).is_err() {
        return defer("a record whose YAML this port does not write back");
    }
    let folder = match &root {
        Some(root) => folders.memory_folder(root).ok(),
        None => None,
    };
    let Some(lifetimes) = load_for(call.env, call.store, folder.as_deref(), scope) else {
        return defer("settings Python reports problems about");
    };
    let verdict = match plan(memory, &call.options, &lifetimes, call.today) {
        Err(Outcome::Defer(why)) => return defer(&why),
        other => other,
    };
    let registry = if verdict.is_ok() {
        registry(call, root.as_deref(), scope)?
    } else {
        None
    };
    Ok(Decision {
        memory: memory.clone(),
        screened,
        verdict,
        registry,
        root,
    })
}

/// The lines Python prints after a successful observation.
fn observed_lines(before: &Memory, after: &Memory, today: &str, end_chosen: bool) -> String {
    let renewed = after.valid_until.as_deref();
    let revived = before.valid_until.as_deref().is_some_and(|end| end < today)
        && renewed.is_some_and(|end| end >= today);
    let tail = match renewed {
        Some(end) if revived => format!("; valid until {end}"),
        _ => String::new(),
    };
    let mut text = format!("m:{}\tobserved {}{tail}", after.handle, after.observed);
    if let Some(note) = manual_end_note(before, today, end_chosen) {
        text.push('\n');
        text.push_str(&note);
    }
    text.push('\n');
    text
}

/// The writes of one call, after every decision.
fn apply(call: &Call, decision: Decision) -> Outcome {
    if let Err(outcome) = decision.screened.make_list() {
        return outcome;
    }
    let plan = match decision.verdict {
        Ok(plan) => plan,
        Err(refusal) => return refusal,
    };
    let memory = &decision.memory;
    let failed = |message: &str| refuse(message);
    if plan.log
        && let Err(error) = log_before(memory, "confirm", &usage::utc_stamp(call.env))
    {
        return failed(&error.message);
    }
    let mut after = memory.clone();
    for changes in &plan.writes {
        after = match update(&after, call.today, changes) {
            Ok(after) => after,
            Err(UpdateError::Python(error)) => return failed(&error.message),
            Err(error) => return failed(&error.to_string()),
        };
    }
    if let (Some(root), true) = (&decision.root, decision.registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let entry = [
        ("cmd", Json::Str(call.command.to_owned())),
        ("scope", Json::Str(memory.scope.to_owned())),
    ];
    log_usage_line(call.store, &entry, call.env, call.cwd);
    let stdout = match plan.report {
        Report::Observed { end_chosen } => observed_lines(memory, &after, call.today, end_chosen),
        Report::Lines(lines) => format!("{}\n", lines.join("\n")),
    };
    done(stdout, String::new(), if plan.repeated { 3 } else { 0 })
}

/// `moved to` refusal: a record the dead source of a `mem move`.
fn moved(memory: &Memory) -> Option<Outcome> {
    let to = memory.moved_to.as_deref()?;
    let project = to.rsplit_once('/').map_or("", |(head, _)| head);
    Some(refuse(&format!(
        "m:{} moved to {project}: run it there",
        memory.handle
    )))
}

/// Runs the command. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
#[must_use]
pub fn run(call: &Call) -> Outcome {
    if let Err(Outcome::Defer(why)) = decide(call) {
        return Outcome::Defer(why);
    }
    run_locked(call.env, || {
        decide(call).map(|decision| apply(call, decision))
    })
}

fn decide(call: &Call) -> Result<Decision, Outcome> {
    call.options.parsed()?;
    let Ok(folders) = Folders::new(call.env) else {
        return defer("a location Python resolves with side effects");
    };
    let Ok(root) = folders.project_root(call.cwd, None) else {
        return defer("a project root Python resolves with side effects");
    };
    let project = match &root {
        Some(root) => match folders.memory_folder(root) {
            Ok(folder) => load_memories(&folder, Scope::Project),
            Err(_) => return defer("a linked project folder"),
        },
        None => Vec::new(),
    };
    let global = match folders.memories_root(call.store) {
        Ok(Some(folder)) => load_memories(&folder, Scope::Global),
        Ok(None) => Vec::new(),
        Err(_) => return defer("a global folder Python resolves differently"),
    };
    prepare(call, &folders, &project, &global, root)
}
