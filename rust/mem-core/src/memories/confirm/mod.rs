//! `mem confirm` and `mem observe` without options (`commands/memory/marks.py::cmd_confirm` through
//! `_confirm_observe`, `commands/memory/shared.py::_act`, `memories/write.py::observe`): count one more observation
//! of a memory, renew its end date by the lifetime of its kind and say so.
//!
//! The command runs in Python's order: the write lock, the memories of the project and of the global scope, the
//! refusals, the log line, the one `update`, the registry refresh of the project, the usage line. Everything the
//! port cannot answer the way Python does (a handle that is not in the chosen scope, so parents and children must
//! be read, an unreadable record, settings Python would complain about, a registry it cannot write back) is
//! decided before the first write and returns [`Outcome::Defer`] with the lock released, so the caller hands the
//! whole command to Python.

use super::command::lifetimes::load_for;
use super::command::{
    Outcome, defer, done, in_read_only_store, log_usage_line, plan_registry, plus_days,
    refresh_registry, run_locked,
};
use super::{MANUAL, Memory, Scope, UpdateError, load_memories, log_before, update, writable};
use crate::config::Env;
use crate::memories::search::Folders;
use crate::session::register;
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::path::{Path, PathBuf};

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

/// `_manual_end_note`: why a memory stays hidden, one line.
fn manual_end_note(m: &Memory, today: &str) -> Option<String> {
    let end = m.valid_until.as_deref()?;
    (m.valid_until_set == Some(MANUAL) && end < today).then(|| {
        format!(
            "m:{}\tits end date {end} is manual, so it stays past: set a new one with --for or --until",
            m.handle
        )
    })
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

struct Prepared<'a> {
    memory: &'a Memory,
    changes: Vec<(String, Option<Value>)>,
    registry: Option<register::Planned>,
    root: Option<PathBuf>,
}

fn prepare<'a>(
    call: &Call,
    folders: &Folders,
    project: &'a [Memory],
    global: &'a [Memory],
    root: Option<PathBuf>,
) -> Result<Prepared<'a>, Outcome> {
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
    let scope = if memory.scope == "project" {
        Scope::Project
    } else {
        Scope::Global
    };
    let observed: u64 = memory
        .observed
        .parse()
        .or_else(|_| defer("an observed count that is not a number"))?;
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
    let mut changes = vec![
        (
            "observed".to_owned(),
            Some(Value::Int((observed + 1).to_string())),
        ),
        (
            "last_observed".to_owned(),
            Some(Value::Date(call.today.to_owned())),
        ),
    ];
    // `renewed`: a date or a "no date" chosen by hand and a transcript record are never renewed by the kind
    if memory.valid_until_set != Some(MANUAL) && memory.origin != Some("transcript") {
        let end = match lifetimes.of(memory.kind) {
            None => None,
            Some(days) => match plus_days(call.today, days) {
                Some(end) => Some(end),
                None => return defer("an end date past the year 9999"),
            },
        };
        if let Some(end) = end
            && memory
                .valid_until
                .as_deref()
                .is_none_or(|current| current < end.as_str())
        {
            changes.push(("valid_until".to_owned(), Some(Value::Date(end))));
        }
    }
    let registry = registry(call, root.as_deref(), scope)?;
    Ok(Prepared {
        memory,
        changes,
        registry,
        root,
    })
}

/// The lines Python prints after a successful observation.
fn lines(before: &Memory, after: &Memory, today: &str) -> String {
    let renewed = after.valid_until.as_deref();
    let revived = before.valid_until.as_deref().is_some_and(|end| end < today)
        && renewed.is_some_and(|end| end >= today);
    let tail = match renewed {
        Some(end) if revived => format!("; valid until {end}"),
        _ => String::new(),
    };
    let mut text = format!("m:{}\tobserved {}{tail}", after.handle, after.observed);
    if let Some(note) = manual_end_note(before, today) {
        text.push('\n');
        text.push_str(&note);
    }
    text.push('\n');
    text
}

/// The writes of one call, after every decision.
fn apply(call: &Call, prepared: &Prepared) -> Outcome {
    let memory = prepared.memory;
    let failed = |message: String| done(String::new(), format!("mem: {message}\n"), 2);
    if let Err(error) = log_before(memory, "confirm", &usage::utc_stamp(call.env)) {
        return failed(error.message);
    }
    let after = match update(memory, call.today, &prepared.changes) {
        Ok(after) => after,
        Err(UpdateError::Python(error)) => return failed(error.message),
        Err(error) => return failed(error.to_string()),
    };
    if let (Some(root), true) = (&prepared.root, prepared.registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let entry = [
        ("cmd", Json::Str(call.command.to_owned())),
        ("scope", Json::Str(memory.scope.to_owned())),
    ];
    log_usage_line(call.store, &entry, call.env, call.cwd);
    done(lines(memory, &after, call.today), String::new(), 0)
}

/// `moved to` refusal: a record the dead source of a `mem move`.
fn moved(memory: &Memory) -> Option<Outcome> {
    let to = memory.moved_to.as_deref()?;
    let project = to.rsplit_once('/').map_or("", |(head, _)| head);
    Some(done(
        String::new(),
        format!(
            "mem: m:{} moved to {project}: run it there\n",
            memory.handle
        ),
        2,
    ))
}

/// Runs the command under the write lock. Nothing is written when the answer is [`Outcome::Defer`].
#[must_use]
pub fn run(call: &Call) -> Outcome {
    run_locked(call.env, || decide(call))
}

fn decide(call: &Call) -> Result<Outcome, Outcome> {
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
    let prepared = prepare(call, &folders, &project, &global, root)?;
    Ok(apply(call, &prepared))
}
