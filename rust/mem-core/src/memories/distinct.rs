//! `mem distinct m:A m:B` (`commands/memory/pairs.py::cmd_distinct`, `_distinct_pair`, `_two`, `shared.py::_act`):
//! record that two memories of the same scope are different claims, so the curation queue stops pairing them.
//! Each record lists the other in `distinct_from` (sorted, without repeats); nothing else changes.
//!
//! Native when both handles are in the scope the call names (the project's, or the global one with `--global`)
//! and at least one is spelled `m:` (two bare names may be notes, which Python marks in its own way). Everything
//! else (a handle in another scope, a parent or child holding it, the same handle twice, a record the port
//! cannot write back) goes to Python before any write, as for `merge`, which this mirrors.
//!
//! [`distinct_pair`] and [`distinct_deferral`] are the write core and its pre-check, apart from the argv and the
//! lookup, for the commands that decide a pair (`settle apply`).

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

/// Both records and the registry change, decided and not written.
struct Decision {
    first: Memory,
    second: Memory,
    registry: Option<register::Planned>,
    root: Option<PathBuf>,
}

fn name(handle: &str) -> &str {
    handle.strip_prefix("m:").unwrap_or(handle)
}

/// Everything `cmd_distinct` decides before its first write; `Err` is a deferral, or the refusal Python gives.
fn decide(call: &Call, other: &str) -> Result<Decision, Outcome> {
    if !call.handle.starts_with("m:") && !other.starts_with("m:") {
        return defer("two names without `m:`: they may be notes");
    }
    if name(call.handle) == name(other) {
        return defer("the same memory twice: Python words the refusal");
    }
    let scopes = scope::load(call.env, call.cwd, call.store)?;
    let list = if call.is_global {
        &scopes.global
    } else {
        &scopes.project
    };
    let (Some(first), Some(second)) = (held(list, name(call.handle)), held(list, name(other)))
    else {
        return defer("a handle that is not in the scope the call names");
    };
    let both = [first, second];
    writable_records(call.store, both)?;
    if let Some(refused) = both.iter().find_map(|memory| scope::moved(memory)) {
        return Err(refused);
    }
    rewritable(both)?;
    let root = scopes.root.clone();
    let registry = scope::registry(call.env, root.as_deref(), first.scope, call.today)?;
    Ok(Decision {
        first: first.clone(),
        second: second.clone(),
        registry,
        root,
    })
}

/// `_distinct_pair`'s change to `memory`: its `distinct_from` with `other` added, sorted, without repeats.
fn marked_apart(memory: &Memory, other: &Memory) -> [(String, Option<Value>); 1] {
    let mut names: Vec<String> = memory.distinct_from.clone();
    names.push(other.handle.clone());
    names.sort();
    names.dedup();
    [(
        "distinct_from".to_owned(),
        Some(Value::List(names.into_iter().map(Value::Str).collect())),
    )]
}

/// Whether both records can be marked, decided before any lock: both are readable and outside a read-only store,
/// and the YAML of each is written back exactly. `settle apply` decides a row through this.
///
/// # Errors
/// [`Outcome::Defer`] for a record the port cannot write back exactly.
pub fn distinct_deferral(
    store: Option<&Path>,
    first: &Memory,
    second: &Memory,
) -> Result<(), Outcome> {
    writable_records(store, [first, second])?;
    rewritable([first, second])
}

fn rewritable(both: [&Memory; 2]) -> Result<(), Outcome> {
    if both.iter().any(|memory| writable(memory).is_err()) {
        return defer("a record whose YAML this port does not write back");
    }
    Ok(())
}

/// `_distinct_pair`'s writes, in Python's order: the log line of each record, then each record marked. `now` is
/// the stamp `usage::utc_stamp` gives. The line it prints.
///
/// # Errors
/// The failure, after the writes that came before it.
pub fn distinct_pair(
    first: &Memory,
    second: &Memory,
    today: &str,
    now: &str,
) -> Result<String, PairFailure> {
    log_before(first, "distinct", now)
        .and_then(|()| log_before(second, "distinct", now))
        .map_err(|error| of_py(&error))?;
    for (memory, other) in [(first, second), (second, first)] {
        update(memory, today, &marked_apart(memory, other)).map_err(|error| of_update(&error))?;
    }
    Ok(format!(
        "m:{}\tkept apart from m:{}",
        first.handle, second.handle
    ))
}

fn apply(call: &Call, decision: &Decision) -> Outcome {
    let (first, second) = (&decision.first, &decision.second);
    let now = usage::utc_stamp(call.env);
    let line = match distinct_pair(first, second, call.today, &now) {
        Ok(line) => line,
        Err(failure) => return refusal("", &failure.message),
    };
    if let (Some(root), true) = (&decision.root, decision.registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let entry = [
        ("cmd", Json::Str("distinct".to_owned())),
        ("scope", Json::Str(first.scope.name().to_owned())),
    ];
    log_usage_line(call.store, &entry, call.env, call.cwd);
    done(format!("{line}\n"), String::new(), 0)
}

/// `mem distinct A B`. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
#[must_use]
pub fn distinct(call: &Call, other: &str) -> Outcome {
    if let Err(Outcome::Defer(why)) = decide(call, other) {
        return Outcome::Defer(why);
    }
    run_locked(call.env, || {
        decide(call, other).map(|decision| apply(call, &decision))
    })
}

#[cfg(test)]
mod tests {
    use super::marked_apart;
    use crate::memories::{Memory, Scope};
    use crate::yaml::Value;

    #[test]
    fn the_other_handle_joins_the_list_sorted_and_without_repeats() {
        let mut memory = Memory::base(Scope::Project, "a");
        memory.distinct_from = ["zeta", "beta", "beta"].map(str::to_owned).to_vec();
        let other = Memory::base(Scope::Project, "alpha");
        let [(key, Some(Value::List(items)))] = marked_apart(&memory, &other) else {
            panic!("one list");
        };
        assert_eq!(key, "distinct_from");
        assert_eq!(
            items,
            ["alpha", "beta", "zeta"].map(|s| Value::Str(s.to_owned()))
        );
    }
}
