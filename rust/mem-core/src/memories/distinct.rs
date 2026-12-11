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

use super::command::act::Call;
use super::command::{Outcome, decided_then_locked, defer_unported};
use super::pair::{Pair, PairFailure, finish, locate, of_py, of_update, writable_records};
use super::{Memory, log_before, update, writable};
use crate::usage;
use crate::yaml::Value;
use std::path::Path;

/// Everything `cmd_distinct` decides before its first write; `Err` is a deferral, or the refusal Python gives.
fn decide(call: &Call, other: &str) -> Result<Pair, Outcome> {
    if call.store.is_some() && !call.handle.starts_with("m:") && !other.starts_with("m:") {
        return defer_unported("two names without `m:`: they may be notes");
    }
    let pair = locate(call, other)?;
    rewritable([&pair.first, &pair.second])?;
    pair.planned(call)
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
        return defer_unported("a record whose YAML this port does not write back");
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

fn apply(call: &Call, pair: &Pair) -> Outcome {
    let written = distinct_pair(
        &pair.first,
        &pair.second,
        call.today,
        &usage::utc_stamp(call.env),
    );
    finish(call, "distinct", pair, written)
}

/// `mem distinct A B`. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
#[must_use]
pub fn distinct(call: &Call, other: &str) -> Outcome {
    decided_then_locked(call.env, || decide(call, other), |pair| apply(call, &pair))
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
