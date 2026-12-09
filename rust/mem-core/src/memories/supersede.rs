//! `mem supersede` (`commands/memory/pairs.py::cmd_supersede`, `_two`, `_supersede_pair`, `shared.py::_act`): mark
//! one memory as superseded by another of the same scope. Only the old record is written; the new one is read.
//!
//! Native when both handles are in the scope the call names (the project's, or the global one with `--global`).
//! Everything else (a handle in another scope, a parent or child holding it, the same handle twice, a record the
//! port cannot write back) goes to Python before any write, as for `merge`, which this mirrors.

use super::command::act::{Call, refusal};
use super::command::scope::{self, held};
use super::command::{Outcome, defer, done, log_usage_line, refresh_registry, run_locked};
use super::merge::writable_records;
use super::pair::{PairFailure, of_py, of_update};
use super::{Memory, log_before, update, writable};
use crate::memories::locations::register;
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::path::{Path, PathBuf};

/// The two records and the registry change, decided and not written.
struct Decision {
    old: Memory,
    new: Memory,
    registry: Option<register::Planned>,
    root: Option<PathBuf>,
}

fn name(handle: &str) -> &str {
    handle.strip_prefix("m:").unwrap_or(handle)
}

/// Everything `cmd_supersede` decides before its first write; `Err` is a deferral, or the refusal Python gives.
fn decide(call: &Call, new: &str) -> Result<Decision, Outcome> {
    if name(call.handle) == name(new) {
        return defer("the same memory twice: Python words the refusal");
    }
    let scopes = scope::load(call.env, call.cwd, call.store)?;
    let list = if call.is_global {
        &scopes.global
    } else {
        &scopes.project
    };
    let (Some(old), Some(new)) = (held(list, name(call.handle)), held(list, name(new))) else {
        return defer("a handle that is not in the scope the call names");
    };
    let both = [old, new];
    writable_records(call.store, both)?;
    if let Some(refused) = both.iter().find_map(|memory| scope::moved(memory)) {
        return Err(refused);
    }
    rewritable(old)?;
    let root = scopes.root.clone();
    let registry = scope::registry(call.env, root.as_deref(), old.scope, call.today)?;
    Ok(Decision {
        old: old.clone(),
        new: new.clone(),
        registry,
        root,
    })
}

/// Whether the old record can be marked, decided before any lock: both are readable and outside a read-only
/// store, and the YAML of the old one is written back exactly. `settle apply` decides a row through this.
///
/// # Errors
/// [`Outcome::Defer`] for a record the port cannot write back exactly.
pub fn supersede_deferral(store: Option<&Path>, old: &Memory, new: &Memory) -> Result<(), Outcome> {
    writable_records(store, [old, new])?;
    rewritable(old)
}

fn rewritable(old: &Memory) -> Result<(), Outcome> {
    if writable(old).is_err() {
        return defer("a record whose YAML this port does not write back");
    }
    Ok(())
}

/// `_supersede_pair`'s writes, in Python's order: the log line, then the mark on the old record. `now` is the
/// stamp `usage::utc_stamp` gives. The line it prints.
///
/// # Errors
/// The failure, after the writes that came before it.
pub fn supersede_pair(
    old: &Memory,
    new: &Memory,
    today: &str,
    now: &str,
) -> Result<String, PairFailure> {
    let changes = [
        (
            "status".to_owned(),
            Some(Value::Str("superseded".to_owned())),
        ),
        (
            "superseded_by".to_owned(),
            Some(Value::Str(new.handle.clone())),
        ),
    ];
    log_before(old, "supersede", now).map_err(|error| of_py(&error))?;
    update(old, today, &changes).map_err(|error| of_update(&error))?;
    Ok(format!("m:{}\tsuperseded by m:{}", old.handle, new.handle))
}

fn apply(call: &Call, decision: &Decision) -> Outcome {
    let (old, new) = (&decision.old, &decision.new);
    let now = usage::utc_stamp(call.env);
    let line = match supersede_pair(old, new, call.today, &now) {
        Ok(line) => line,
        Err(failure) => return refusal("", &failure.message),
    };
    if let (Some(root), true) = (&decision.root, decision.registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let entry = [
        ("cmd", Json::Str("supersede".to_owned())),
        ("scope", Json::Str(old.scope.name().to_owned())),
    ];
    log_usage_line(call.store, &entry, call.env, call.cwd);
    done(format!("{line}\n"), String::new(), 0)
}

/// `mem supersede OLD NEW`. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
#[must_use]
pub fn supersede(call: &Call, new: &str) -> Outcome {
    if let Err(Outcome::Defer(why)) = decide(call, new) {
        return Outcome::Defer(why);
    }
    run_locked(call.env, || {
        decide(call, new).map(|decision| apply(call, &decision))
    })
}
