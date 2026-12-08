//! `mem supersede` (`commands/memory/pairs.py::cmd_supersede`, `_two`, `_supersede_pair`, `shared.py::_act`): mark
//! one memory as superseded by another of the same scope. Only the old record is written; the new one is read.
//!
//! Native when both handles are in the scope the call names (the project's, or the global one with `--global`).
//! Everything else (a handle in another scope, a parent or child holding it, the same handle twice, a record the
//! port cannot write back) goes to Python before any write, as for `merge`, which this mirrors.

use super::command::act::{Call, refusal};
use super::command::scope::{self, held};
use super::command::{
    Outcome, defer, done, in_read_only_store, log_usage_line, refresh_registry, run_locked,
};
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
    for memory in both {
        let path = memory.path.as_deref().unwrap_or(Path::new(""));
        if memory.error.is_some() {
            return defer("an unreadable record");
        }
        if in_read_only_store(call.store, &[path]) {
            return defer("a record in a read-only store");
        }
    }
    if let Some(refused) = both.iter().find_map(|memory| scope::moved(memory)) {
        return Err(refused);
    }
    if writable(old).is_err() {
        return defer("a record whose YAML this port does not write back");
    }
    let root = scopes.root.clone();
    let registry = scope::registry(call.env, root.as_deref(), old.scope, call.today)?;
    Ok(Decision {
        old: old.clone(),
        new: new.clone(),
        registry,
        root,
    })
}

/// The writes, in Python's order: the log line, then the mark on the old record.
fn apply(call: &Call, decision: &Decision) -> Outcome {
    let (old, new) = (&decision.old, &decision.new);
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
    let now = usage::utc_stamp(call.env);
    let written = log_before(old, "supersede", &now)
        .map_err(|error| error.message)
        .and_then(|()| {
            update(old, call.today, &changes)
                .map(|_| ())
                .map_err(|error| error.to_string())
        });
    if let Err(message) = written {
        return refusal("", &message);
    }
    if let (Some(root), true) = (&decision.root, decision.registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let entry = [
        ("cmd", Json::Str("supersede".to_owned())),
        ("scope", Json::Str(old.scope.name().to_owned())),
    ];
    log_usage_line(call.store, &entry, call.env, call.cwd);
    done(
        format!("m:{}\tsuperseded by m:{}\n", old.handle, new.handle),
        String::new(),
        0,
    )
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
