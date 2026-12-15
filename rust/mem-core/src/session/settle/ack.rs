//! `mem settle ack` (`commands/memory/settle.py::_settle_ack`, `settle/verdicts.py::ack`): mark every settling
//! acknowledged and say how many were not yet.
//!
//! Python takes no lock: it loads the state (writing it on first use, see [`first_use`]), reads the log, sets `acked`
//! to the newest settling number and writes the state again. The port does the same writes in the same order. What
//! it cannot match (an `acked` or a state outside the value model, a log line of another type, a settling numbered
//! by a truth value) is a deferral decided before the first write.

use super::first_use::{self, replace_state};
use super::state::{Stored, read_state};
use super::{acked, deferred, integer, read_log, undone_dates};
use crate::memories::{Outcome, Scope, defer_unported, done, load_memories};
use crate::py::json::value::PyValue;
use std::path::Path;

/// Runs the command in the memories `folder`.
pub(super) fn run(folder: &Path) -> Result<Outcome, Outcome> {
    let (mut state, init) = match read_state(folder)? {
        Stored::Existing(state) => (state, None),
        Stored::FirstUse => {
            let memories = load_memories(folder, Scope::Global);
            let init = first_use::plan(folder, &memories)?;
            (init.state.clone(), Some(init))
        }
    };
    let counted = count(folder, &state);
    // everything that hands the call over comes before the first write; a refusal comes after the first use
    if let Err(deferral @ Outcome::Defer(_)) = counted {
        return Err(deferral);
    }
    if let Some(init) = &init {
        init.write(folder)?;
    }
    let (top, fresh) = counted?;
    state.set("acked", PyValue::Int(top));
    replace_state(folder, &state.dumps(), init.is_some())?;
    Ok(done(format!("acknowledged {fresh}\n"), String::new(), 0))
}

/// The newest settling number (0 for none) and how many settlings are neither acknowledged nor undone.
fn count(folder: &Path, state: &super::state::State) -> Result<(i128, usize), Outcome> {
    let log = read_log(folder)?;
    let undone = undone_dates(&log);
    let mut seqs = Vec::new();
    for entry in &log {
        match entry.get("seq") {
            Some(PyValue::Bool(_)) => {
                return defer_unported("a settling numbered by a truth value");
            }
            seq => {
                if let Some(seq) = integer(seq) {
                    seqs.push(seq);
                }
            }
        }
    }
    let top = seqs.iter().copied().max().unwrap_or(0);
    if seqs.is_empty() {
        return Ok((top, 0));
    }
    // `state.get("acked", 0) < seq` raises on a value that is no number
    let acked = acked(state.get("acked")).map_err(deferred)?;
    let fresh = seqs
        .iter()
        .filter(|seq| acked.below(**seq) && !undone.get(seq).is_some_and(|date| date.truthy()))
        .count();
    Ok((top, fresh))
}
