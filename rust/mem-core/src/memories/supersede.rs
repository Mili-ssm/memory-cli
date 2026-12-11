//! `mem supersede` (`commands/memory/pairs.py::cmd_supersede`, `_two`, `_supersede_pair`, `shared.py::_act`): mark
//! one memory as superseded by another of the same scope. Only the old record is written; the new one is read.
//!
//! Native when both handles are in the scope the call names (the project's, or the global one with `--global`).
//! Everything else (a handle in another scope, a parent or child holding it, the same handle twice, a record the
//! port cannot write back) goes to Python before any write, as for `merge`, which this mirrors.

use super::command::act::Call;
use super::command::{Outcome, decided_then_locked, defer_unported};
use super::pair::{Pair, PairFailure, finish, locate, of_py, of_update, writable_records};
use super::{Memory, log_before, update, writable};
use crate::usage;
use crate::yaml::Value;
use std::path::Path;

/// Everything `cmd_supersede` decides before its first write; `Err` is a deferral, or the refusal Python gives.
fn decide(call: &Call, new: &str) -> Result<Pair, Outcome> {
    let pair = locate(call, new)?;
    rewritable(&pair.first)?;
    pair.planned(call)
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
        return defer_unported("a record whose YAML this port does not write back");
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

fn apply(call: &Call, pair: &Pair) -> Outcome {
    let written = supersede_pair(
        &pair.first,
        &pair.second,
        call.today,
        &usage::utc_stamp(call.env),
    );
    finish(call, "supersede", pair, written)
}

/// `mem supersede OLD NEW`. Nothing is written, and no lock is taken, when the answer is [`Outcome::Defer`].
#[must_use]
pub fn supersede(call: &Call, new: &str) -> Outcome {
    decided_then_locked(call.env, || decide(call, new), |pair| apply(call, &pair))
}
