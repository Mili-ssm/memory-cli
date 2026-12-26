//! What a run leaves in the settle state (`_Run.finish`): the pairs offered twice without a decision are logged as
//! `left`, the handles judged and the end of the run are written to `.settle-state.json`.
//!
//! Python reads the memories again here, because a merged record drops out of the pairs; the port does too. The
//! shapes of the state it reads are checked before the first write ([`check`]), so this never defers.

use super::log::{Settling, code_point_order, line};
use super::run::{Run, sorted_pair};
use crate::memories::{Memory, Outcome, Scope, done, load_memories};
use crate::platform::safe_io;
use crate::py::json::value::PyValue;
use crate::session::settle::STATE_NAME;
use crate::session::settle::found::{pair_key, pending, unjudged};
use crate::session::settle::state::{State, sorted_unique, strings};
use std::collections::HashSet;

/// `OFFERS_BEFORE_LEFT`: a pair offered this many times without an applied decision is left as it is.
const OFFERS_BEFORE_LEFT: i128 = 2;

type Pair = (String, String);

fn damaged(why: &str) -> Outcome {
    done(
        String::new(),
        format!("mem: the settle state cannot be used ({why}): repair or remove it by hand\n"),
        2,
    )
}

/// The shapes of the state `finish` reads, as Python reads them without raising: the pairs offered and the handles
/// covered are lists of texts, the offer counts whole numbers.
///
/// # Errors
/// The refusal of a state with a value of a shape no version writes.
pub(super) fn check(state: &State) -> Result<(), Outcome> {
    let texts = |items: &[PyValue]| items.iter().all(|item| item.as_text().is_some());
    if let Some(PyValue::List(pairs)) = state.get("offered_pairs") {
        for pair in pairs {
            if let PyValue::List(items) = pair
                && !texts(items)
            {
                return Err(damaged("offered pairs that are not texts"));
            }
        }
    }
    if let Some(PyValue::List(items)) = state.get("offered")
        && !texts(items)
    {
        return Err(damaged("offered handles that are not texts"));
    }
    match state.get("offers") {
        None => Ok(()),
        Some(PyValue::Dict(counts)) if counts.iter().all(|(_, n)| n.as_int().is_some()) => Ok(()),
        Some(other) if !other.truthy() => Ok(()),
        Some(_) => Err(damaged("its offers are not a table of whole numbers")),
    }
}

fn texts_of(items: &[PyValue]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| item.as_text().map(str::to_owned))
        .collect()
}

/// `{frozenset(p) for p in offered_pairs if list}` limited to pairs of two handles.
fn offered_pairs(state: &State) -> Vec<Pair> {
    let Some(PyValue::List(pairs)) = state.get("offered_pairs") else {
        return Vec::new();
    };
    let mut found: Vec<Pair> = pairs
        .iter()
        .filter_map(|pair| match pair {
            PyValue::List(items) => match texts_of(items).as_slice() {
                [a, b] if a != b => Some(sorted_pair(a, b)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    found.sort_by(|a, b| code_point_order(&pair_key(&a.0, &a.1), &pair_key(&b.0, &b.1)));
    found.dedup();
    found
}

fn count_of(state: &State, key: &str) -> i128 {
    match state.get("offers") {
        Some(PyValue::Dict(counts)) => counts
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, count)| count.as_int())
            .unwrap_or(0),
        _ => 0,
    }
}

impl Run<'_> {
    /// `_log_left`.
    fn log_left(&mut self, (a, b): &Pair, count: i128) -> Result<(), Outcome> {
        let (newer, older) = self.judge.sides_of(a, b);
        self.seq += 1;
        let reason = format!("no decision after {count} offers");
        let entry = Settling {
            seq: self.seq,
            date: self.request.today,
            decision: "left",
            older,
            newer,
            reason: &reason,
            files: Vec::new(),
            partial: false,
        };
        self.append(&line(&entry))
    }

    /// `_Run.finish`: logs the `left` pairs and writes the state.
    ///
    /// # Errors
    /// The answer of a command whose write failed.
    pub(super) fn finish(
        &mut self,
        mut state: State,
        listed: &HashSet<Pair>,
        now: f64,
    ) -> Result<(), Outcome> {
        let after: Vec<Memory> = load_memories(self.folder, Scope::Global);
        let judged_now: Vec<String> = state.judged().into_iter().map(str::to_owned).collect();
        let judged: HashSet<&str> = judged_now.iter().map(String::as_str).collect();
        let covered = match state.get("offered") {
            Some(PyValue::List(items)) => texts_of(items),
            _ => unjudged(&after, &judged),
        };
        let still: HashSet<Pair> = pending(&after, &judged, self.request.today)
            .iter()
            .map(|found| sorted_pair(&found.a, &found.b))
            .collect();
        let mut offers = Vec::new();
        let mut retained = Vec::new();
        for pair in offered_pairs(&state) {
            if !listed.contains(&pair) || !still.contains(&pair) || self.decided.contains(&pair) {
                continue;
            }
            let key = pair_key(&pair.0, &pair.1);
            let count = count_of(&state, &key);
            if count < OFFERS_BEFORE_LEFT {
                offers.push((key, PyValue::Int(count)));
                retained.push(pair);
            } else {
                self.log_left(&pair, count)?;
            }
        }
        let waiting: HashSet<&str> = retained
            .iter()
            .flat_map(|(a, b)| [a.as_str(), b.as_str()])
            .filter(|handle| !judged.contains(handle))
            .collect();
        let stems: HashSet<&str> = after.iter().map(|memory| memory.handle.as_str()).collect();
        let kept = judged_now
            .iter()
            .chain(&covered)
            .filter(|handle| !waiting.contains(handle.as_str()) && stems.contains(handle.as_str()))
            .cloned()
            .collect();
        state.set("judged", strings(sorted_unique(kept)));
        state.set("offered", PyValue::Null);
        state.set("offered_pairs", PyValue::Null);
        state.set("offers", PyValue::Dict(offers));
        state.set("last_apply", PyValue::Float(now));
        let path = self.folder.join(STATE_NAME);
        safe_io::replace_file(&path, state.dumps().as_bytes(), Some(0o600)).map_err(|error| {
            done(
                String::new(),
                format!("mem: {}\n", crate::files::io_error(&path, &error).message),
                2,
            )
        })
    }
}
