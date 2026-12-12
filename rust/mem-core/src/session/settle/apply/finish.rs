//! What a run leaves in the settle state (`_Run.finish`): the pairs offered twice without a decision are logged as
//! `left`, the handles judged and the end of the run are written to `.settle-state.json`.
//!
//! Python reads the memories again here, because a merged record drops out of the pairs; the port does too. The
//! shapes of the state it reads are checked before the first write ([`check`]), so this never defers.

use super::log::{Settling, code_point_order, line};
use super::run::{Run, sorted_pair};
use crate::memories::{Memory, Outcome, Scope, defer_unported, done, load_memories};
use crate::platform::safe_io;
use crate::session::settle::STATE_NAME;
use crate::session::settle::found::{pair_key, pending, unjudged};
use crate::session::settle::state::{Json, State, sorted_unique};
use std::collections::HashSet;

/// `OFFERS_BEFORE_LEFT`: a pair offered this many times without an applied decision is left as it is.
const OFFERS_BEFORE_LEFT: i64 = 2;

type Pair = (String, String);

/// The shapes of the state `finish` reads, as Python reads them without raising: the pairs offered and the handles
/// covered are lists of texts, the offer counts whole numbers.
///
/// # Errors
/// [`Outcome::Defer`] for a state this port does not read like Python.
pub(super) fn check(state: &State) -> Result<(), Outcome> {
    let texts = |items: &[Json]| items.iter().all(|item| matches!(item, Json::Str(_)));
    if let Some(Json::List(pairs)) = state.get("offered_pairs") {
        for pair in pairs {
            if let Json::List(items) = pair
                && !texts(items)
            {
                return defer_unported("offered pairs that are not texts");
            }
        }
    }
    if let Some(Json::List(items)) = state.get("offered")
        && !texts(items)
    {
        return defer_unported("offered handles that are not texts");
    }
    match state.get("offers") {
        None | Some(Json::Null) => Ok(()),
        Some(Json::Obj(counts)) if counts.iter().all(|(_, n)| matches!(n, Json::Int(_))) => Ok(()),
        Some(_) => defer_unported("offers that are not a table of whole numbers"),
    }
}

fn strings(items: &[Json]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            Json::Str(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// `{frozenset(p) for p in offered_pairs if list}` limited to pairs of two handles.
fn offered_pairs(state: &State) -> Vec<Pair> {
    let Some(Json::List(pairs)) = state.get("offered_pairs") else {
        return Vec::new();
    };
    let mut found: Vec<Pair> = pairs
        .iter()
        .filter_map(|pair| match pair {
            Json::List(items) => match strings(items).as_slice() {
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

fn count_of(state: &State, key: &str) -> i64 {
    match state.get("offers") {
        Some(Json::Obj(counts)) => counts
            .iter()
            .find_map(|(name, count)| match count {
                Json::Int(count) if name == key => Some(*count),
                _ => None,
            })
            .unwrap_or(0),
        _ => 0,
    }
}

impl Run<'_> {
    /// `_log_left`.
    fn log_left(&mut self, (a, b): &Pair, count: i64) -> Result<(), Outcome> {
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
            Some(Json::List(items)) => strings(items),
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
                offers.push((key, Json::Int(count)));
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
        state.set("judged", Json::strings(sorted_unique(kept)));
        state.set("offered", Json::Null);
        state.set("offered_pairs", Json::Null);
        state.set("offers", Json::Obj(offers));
        state.set("last_apply", Json::Float(now));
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
