//! The hits of one scope (`memories/matching.py::match_memories`, `memories/stages.py::stage`, and
//! `commands/read.py::_search_scope_hits`, `_forgotten_matches`).

use crate::memories::{Memory, token_set, tokenize, without_stopwords};
use crate::py::dates::epoch_days;
use std::cmp::Ordering;

/// The stage of a memory today (`stages.stage`), computed from its status, its end date and `forget_after`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Live,
    Cold,
    Forgotten,
}

/// `stage`: `None` for an unreadable, refuted or superseded record. `forget_after` is the lifetime in days, `None`
/// for ever.
pub(crate) fn stage(memory: &Memory, today: &str, forget_after: Option<i64>) -> Option<Stage> {
    if memory.error.is_some() {
        return None;
    }
    if memory.status == "forgotten" {
        return Some(Stage::Forgotten);
    }
    if memory.status != "active" {
        return None;
    }
    let ended = match memory.valid_until.as_deref() {
        None => return Some(Stage::Live),
        Some(end) if end >= today => return Some(Stage::Live),
        Some(end) => end,
    };
    let ago = epoch_days(today)? - epoch_days(ended)?;
    Some(match forget_after {
        Some(limit) if ago > limit => Stage::Forgotten,
        _ => Stage::Cold,
    })
}

/// Which memories `match_memories` considers.
#[derive(Debug, Clone, Copy)]
enum Reach {
    /// `include_dead`: every readable memory, whatever its status.
    Everything,
    /// The live ones, then the cold ones by this `forget_after`.
    LiveThenCold(Option<i64>),
}

/// `_is_cold`: `None` when the memory is not a candidate, else whether it is cold.
fn is_cold(memory: &Memory, today: &str, reach: Reach) -> Option<bool> {
    match reach {
        Reach::Everything => Some(false),
        Reach::LiveThenCold(forget_after) => match stage(memory, today, forget_after)? {
            Stage::Live => Some(false),
            Stage::Cold => Some(true),
            Stage::Forgotten => None,
        },
    }
}

/// Order of two Python integers given as decimal text with an optional `-`.
fn cmp_int(a: &str, b: &str) -> Ordering {
    let (a_neg, a_digits) = a.strip_prefix('-').map_or((false, a), |d| (true, d));
    let (b_neg, b_digits) = b.strip_prefix('-').map_or((false, b), |d| (true, d));
    let magnitude = a_digits
        .len()
        .cmp(&b_digits.len())
        .then_with(|| a_digits.cmp(b_digits));
    match (a_neg, b_neg) {
        (false, false) => magnitude,
        (true, true) => magnitude.reverse(),
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
    }
}

struct Scored<'a> {
    memory: &'a Memory,
    in_claim: usize,
    overall: usize,
    cold: bool,
}

impl Scored<'_> {
    /// Best first: live before cold, more terms in the claim, more terms overall, more observed, newer, handle.
    fn order(&self, other: &Self) -> Ordering {
        let (a, b) = (self.memory, other.memory);
        let (created_a, created_b) = (a.created.as_deref(), b.created.as_deref());
        self.cold
            .cmp(&other.cold)
            .then_with(|| other.in_claim.cmp(&self.in_claim))
            .then_with(|| other.overall.cmp(&self.overall))
            .then_with(|| cmp_int(&b.observed, &a.observed))
            .then_with(|| {
                created_b
                    .unwrap_or("0001-01-01")
                    .cmp(created_a.unwrap_or("0001-01-01"))
            })
            .then_with(|| a.handle.cmp(&b.handle))
    }
}

/// `match_memories`: the memories holding at least half (rounded up) of the query's non-stop-word terms, best first.
fn matching<'a>(
    memories: &'a [Memory],
    query_tokens: &[String],
    today: &str,
    reach: Reach,
) -> Vec<&'a Memory> {
    let terms = without_stopwords(query_tokens);
    if terms.is_empty() {
        return Vec::new();
    }
    let need = terms.len().div_ceil(2);
    let mut scored: Vec<Scored> = memories
        .iter()
        .filter(|m| m.error.is_none())
        .filter_map(|memory| {
            let cold = is_cold(memory, today, reach)?;
            let in_claim = token_set(&memory.claim);
            let joined = [
                memory.claim.as_str(),
                memory.context.as_deref().unwrap_or(""),
                &memory.body,
            ]
            .join(" ");
            let overall = tokenize(&joined);
            let overall = terms.iter().filter(|t| overall.contains(t)).count();
            (overall >= need).then(|| Scored {
                memory,
                in_claim: terms.iter().filter(|t| in_claim.contains(*t)).count(),
                overall,
                cold,
            })
        })
        .collect();
    scored.sort_by(Scored::order);
    scored.into_iter().map(|s| s.memory).collect()
}

/// The hits of one scope for one query.
#[derive(Debug)]
pub struct ScopeHits<'a> {
    /// The label of the scope: `project`, `parent: <folder>`, `child: <name>` or `global`.
    pub label: &'a str,
    /// At most the cap, best first.
    pub hits: Vec<&'a Memory>,
    /// How many more match than the cap shows.
    pub more: usize,
    /// How many matching memories search hides because their end date is long past (none with `all_memories`).
    pub forgotten: usize,
    /// The `forget_after` of this scope's lifetimes, in days; `None` for ever. It names the stage of an ended hit.
    pub forget_after: Option<i64>,
}

/// `_search_scope_hits`: the hits of `loaded` (at most `cap`), how many more match, and the forgotten matches it
/// hides. `all_memories` shows every status and hides nothing.
pub(super) fn scope_hits<'a>(
    label: &'a str,
    loaded: &'a [Memory],
    query_tokens: &[String],
    today: &str,
    (cap, all_memories, forget_after): (usize, bool, Option<i64>),
) -> ScopeHits<'a> {
    let (found, forgotten) = if all_memories {
        (matching(loaded, query_tokens, today, Reach::Everything), 0)
    } else {
        let everything = matching(loaded, query_tokens, today, Reach::Everything);
        let hidden = everything
            .iter()
            .filter(|m| {
                m.status == "active" && stage(m, today, forget_after) == Some(Stage::Forgotten)
            })
            .count();
        (
            matching(
                loaded,
                query_tokens,
                today,
                Reach::LiveThenCold(forget_after),
            ),
            hidden,
        )
    };
    let shown = found.len().min(cap);
    ScopeHits {
        label,
        more: found.len() - shown,
        hits: found.into_iter().take(shown).collect(),
        forgotten,
        forget_after,
    }
}

#[cfg(test)]
mod tests;
