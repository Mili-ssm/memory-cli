//! `mem settle pending [--json]` (`commands/memory/settle.py::_settle_pending`, `settle/verdicts.py`): the pairs a
//! settle run is asked to judge, and the state the look at the queue leaves in `.settle-state.json`.
//!
//! Python takes `.settle-lock` without waiting, loads the state (writing it on first use, after the settle lines
//! of the store's `.gitignore` when a `.git` is there, see [`first_use`]), loads the memories, finds the pairs and
//! writes the state again. The port does the same writes in the same order. A lock, state or `.gitignore` Python
//! cannot use is answered with its words, under the lock, which is created first as in Python. What the port cannot
//! match (a state outside the value model, see [`super::state`]) is [`Outcome::Defer`], decided from a read before
//! the lock is opened, so a deferral leaves nothing behind. The memories and the state are read again under the
//! lock, as Python reads them there; a change in between that the port cannot handle defers too, and the lock file
//! left is the one Python takes.
//!
//! No usage line, no store write lock, and `time.time()` is the wall clock: `MEM_TEST_NOW` does not reach it.

#[cfg(test)]
mod tests;

use super::first_use::{self, Init, replace_state};
use super::found::{self, Found, pair_key, pending, sides, unjudged};
use super::state::{State, Stored, read_state_wide, sorted_unique_points, strings};
use super::{Request, lock};
use crate::files::code_points;
use crate::memories::{Outcome, Scope, defer_unported, done, load_memories};
use crate::py::int::int_text;
use crate::py::json::value::PyValue;
use std::collections::HashSet;
use std::path::Path;

/// What the look at the queue does: the first use when there is one, the state to write, and what it prints.
struct Plan {
    init: Option<Init>,
    state: String,
    stdout: String,
}

/// Runs the command in the memories `folder`. A deferral leaves no file or folder behind, except when the
/// memories changed under the lock (then the lock file).
pub(super) fn run(folder: &Path, request: &Request, json: bool) -> Result<Outcome, Outcome> {
    // a refusal is answered under the lock, which Python takes first; only a hand-over is decided here
    if let Err(deferral @ Outcome::Defer(_)) = plan(folder, request, json) {
        return Err(deferral);
    }
    lock::held(folder, || under_lock(folder, request, json))
}

/// What Python does with the lock held: read again, write, print.
fn under_lock(folder: &Path, request: &Request, json: bool) -> Result<Outcome, Outcome> {
    let plan = plan(folder, request, json)?;
    write(folder, &plan)?;
    Ok(done(plan.stdout, String::new(), 0))
}

fn write(folder: &Path, plan: &Plan) -> Result<(), Outcome> {
    if let Some(init) = &plan.init {
        init.write(folder)?;
    }
    replace_state(folder, &plan.state, plan.init.is_some())
}

/// The decision from what is on disk: the writes in Python's order and the answer.
fn plan(folder: &Path, request: &Request, json: bool) -> Result<Plan, Outcome> {
    let memories = load_memories(folder, Scope::Global);
    let (mut state, init) = match read_state_wide(folder)? {
        Stored::Existing(state) => (state, None),
        Stored::FirstUse => {
            let init = first_use::plan(folder, &memories)?;
            (init.state.clone(), Some(init))
        }
    };
    if !state.judged_hashable() {
        // `set(state["judged"])` raises `TypeError`
        return Err(Outcome::byte_exact(
            "a judged value Python cannot put in a set",
        ));
    }
    let handles = state.judged_handles();
    let judged: HashSet<&str> = handles.iter().map(String::as_str).collect();
    let found = pending(&memories, &judged, request.today);
    let fresh = unjudged(&memories, &judged);
    let offered = offer(&state, &found, fresh, request.now)?;
    for (key, value) in offered {
        state.set(key, value);
    }
    let stdout = if json {
        found::json(&found)
    } else {
        found::text(&found)
    };
    Ok(Plan {
        init,
        state: state.dumps(),
        stdout,
    })
}

/// `offer`: the keys the look at the queue sets, in Python's order.
fn offer(
    state: &State,
    found: &[Found],
    unjudged: Vec<String>,
    now: f64,
) -> Result<Vec<(&'static str, PyValue)>, Outcome> {
    if found.is_empty() {
        if !state.judged_all_texts() {
            // `sorted(judged | set(unjudged))` over values that are no texts: raises, or sorts by their type
            return defer_unported("a judged list of values that are no texts, sorted");
        }
        let mut all = state.judged_points();
        all.extend(unjudged.iter().map(|stem| code_points(stem).collect()));
        return Ok(vec![
            ("judged", sorted_unique_points(all)),
            ("offered", PyValue::Null),
            ("offered_pairs", PyValue::Null),
            ("offers", PyValue::Dict(Vec::new())),
            ("last_apply", PyValue::Float(now)),
        ]);
    }
    // `state.get("offers") or {}`: any false value is no offers
    let before = match state.get("offers") {
        None => &[][..],
        Some(PyValue::Dict(pairs)) => pairs.as_slice(),
        Some(other) if !other.truthy() => &[][..],
        Some(_) => return defer_unported("offers that are not a table of counts"),
    };
    let mut offers = Vec::new();
    for pair in found {
        let key = pair_key(&pair.a, &pair.b);
        let count = match before.iter().find(|(name, _)| *name == key) {
            None => 0,
            Some((_, count)) => match as_count(count) {
                Some(count) => count,
                None => return defer_unported("an offer count `int()` does not read here"),
            },
        };
        let Some(next) = count.checked_add(1) else {
            return defer_unported("an offer count too large");
        };
        offers.push((key, PyValue::Int(next)));
    }
    let pairs = found.iter().map(|pair| {
        let (first, second) = sides(&pair.a, &pair.b);
        strings([first, second])
    });
    Ok(vec![
        ("offered", strings(unjudged)),
        ("offered_pairs", PyValue::List(pairs.collect())),
        ("offers", PyValue::Dict(offers)),
    ])
}

/// `int(count)` of an offer count: an integer, a boolean, a float cut towards zero or a text `int()` reads; `None`
/// where Python raises or the number is past 128 bits.
fn as_count(count: &PyValue) -> Option<i128> {
    match count {
        PyValue::Float(f) if f.is_finite() && f.abs() < 1e38 =>
        {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "cut towards zero, bounded above"
            )]
            Some(f.trunc() as i128)
        }
        PyValue::Str(text) => int_text(text)?.parse().ok(),
        other => other.as_int(),
    }
}
