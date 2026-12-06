//! Pairs of memories whose claims contain each other: live ones that may say the same or the opposite (`pairs_by`)
//! and a live one against a refuted one (`refuted_pairs`), with the comparison budget they share
//! (`memories/matching.py`).

use super::tokens::{MIN_TERMS, Tokens, containment, terms, token_set};
use crate::files::code_points;
use crate::memories::Memory;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// The lowest containment `pairs` keeps.
pub const STRONG: f64 = 0.6;

/// Claim comparisons a caller lets pair searches spend; one budget passed to several searches is shared.
/// `exhausted` turns true when a search needed a comparison and none was left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budget {
    pub left: i64,
    pub exhausted: bool,
}

impl Budget {
    #[must_use]
    pub fn new(left: i64) -> Self {
        Self {
            left,
            exhausted: false,
        }
    }

    pub fn spend(&mut self) -> bool {
        if self.left <= 0 {
            self.exhausted = true;
            return false;
        }
        self.left -= 1;
        true
    }
}

/// How `pairs_by` searches: `among` (handles, in the order to search) limits it to pairs with one of them, each
/// pair once; `budget` spends 1 per comparison and stops the search when spent; `floor` is the lowest containment kept.
pub struct PairSearch<'a> {
    pub among: Option<&'a [String]>,
    pub budget: Option<&'a mut Budget>,
    pub floor: f64,
}

/// Two memories and the larger of their two containments.
pub type Pair<'a> = (&'a Memory, &'a Memory, f64);

fn by_handle(a: &Memory, b: &Memory) -> Ordering {
    code_points(&a.handle).cmp(code_points(&b.handle))
}

fn live_by_handle<'a>(memories: &[&'a Memory], today: &str) -> Vec<&'a Memory> {
    let mut live: Vec<_> = memories
        .iter()
        .copied()
        .filter(|m| m.is_live(today))
        .collect();
    live.sort_by(|a, b| by_handle(a, b));
    live
}

fn sort_found(found: &mut [Pair<'_>]) {
    found.sort_by(|x, y| {
        y.2.total_cmp(&x.2)
            .then_with(|| by_handle(x.0, y.0))
            .then_with(|| by_handle(x.1, y.1))
    });
}

/// Every index pair once, or those with an `among` memory in the order of `among`; `visit` returns false to stop.
fn each_pair(
    live: &[&Memory],
    index: &HashMap<&str, usize>,
    among: Option<&[String]>,
    mut visit: impl FnMut(usize, usize) -> bool,
) {
    let Some(among) = among else {
        for i in 0..live.len() {
            for j in i + 1..live.len() {
                if !visit(i, j) {
                    return;
                }
            }
        }
        return;
    };
    let mut seen: HashSet<&str> = HashSet::new();
    for handle in among {
        let Some(&i) = index.get(handle.as_str()) else {
            continue;
        };
        if !seen.insert(handle) {
            continue;
        }
        for (j, other) in live.iter().enumerate() {
            if j != i && !seen.contains(other.handle.as_str()) && !visit(i.min(j), i.max(j)) {
                return;
            }
        }
    }
}

/// The fewest shared terms out of `size` that reach `floor`, by the same division `containment` uses.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "term counts are far below 2^52, and the ratio is non-negative"
)]
fn needed(size: usize, floor: f64) -> usize {
    let ratio = |count: usize| count as f64 / size as f64;
    let mut count = ((floor * size as f64) as usize).max(1);
    while ratio(count) < floor {
        count += 1;
    }
    while count > 1 && ratio(count - 1) >= floor {
        count -= 1;
    }
    count
}

/// Every pair `(i, j)`, `i < j`, that may reach `floor` (above 0, at most 1) in either direction; a pair left out
/// cannot. A claim of `n` terms needs `c` of them in the other claim, so one of its `n - c + 1` rarest terms must
/// be in it (prefix filter).
fn candidates(tokens: &[Tokens], claim_terms: &[Tokens], floor: f64) -> HashSet<(usize, usize)> {
    // No pair scores above 1: a larger floor keeps nothing, and the clamp keeps `needed` within the claim's size.
    let floor = floor.min(1.0);
    let mut postings: HashMap<&str, Vec<usize>> = HashMap::new();
    for (j, claim_tokens) in tokens.iter().enumerate() {
        for token in claim_tokens {
            postings.entry(token).or_default().push(j);
        }
    }
    let mut found = HashSet::new();
    for (i, mine) in claim_terms.iter().enumerate() {
        if mine.len() < MIN_TERMS {
            continue;
        }
        let rank = |t: &&String| postings.get(t.as_str()).map_or(0, Vec::len);
        let mut rarest: Vec<&String> = mine.iter().collect();
        rarest.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
        let take = mine.len() + 1 - needed(mine.len(), floor);
        for term in rarest.into_iter().take(take) {
            for &j in postings.get(term.as_str()).map_or(&[][..], Vec::as_slice) {
                if j != i {
                    found.insert((i.min(j), i.max(j)));
                }
            }
        }
    }
    found
}

fn distinct(a: &Memory, b: &Memory) -> bool {
    a.distinct_from.contains(&b.handle) || b.distinct_from.contains(&a.handle)
}

/// `pairs_by`: pairs of live memories whose claims contain each other with at least `how.floor`, in either
/// direction, best first (ties by the handles). A claim and its negation score as high as a near-copy: a pair means
/// "same or opposite", never "duplicate".
#[must_use]
pub fn pairs_by<'a>(memories: &[&'a Memory], today: &str, how: PairSearch<'_>) -> Vec<Pair<'a>> {
    let live = live_by_handle(memories, today);
    let index: HashMap<&str, usize> = live
        .iter()
        .enumerate()
        .map(|(i, m)| (m.handle.as_str(), i))
        .collect();
    let tokens: Vec<Tokens> = live.iter().map(|m| token_set(&m.claim)).collect();
    let claim_terms: Vec<Tokens> = tokens.iter().map(terms).collect();
    let near = (how.floor > 0.0).then(|| candidates(&tokens, &claim_terms, how.floor));
    let PairSearch {
        among,
        mut budget,
        floor,
    } = how;
    let mut found = Vec::new();
    each_pair(&live, &index, among, |i, j| {
        let (a, b) = (live[i], live[j]);
        if distinct(a, b) {
            return true;
        }
        if budget.as_mut().is_some_and(|budget| !budget.spend()) {
            return false;
        }
        if near.as_ref().is_some_and(|near| !near.contains(&(i, j))) {
            return true; // cannot reach the floor; the budget was spent above
        }
        let score =
            containment(&claim_terms[i], &tokens[j]).max(containment(&claim_terms[j], &tokens[i]));
        if score >= floor {
            found.push((a, b, score));
        }
        true
    });
    sort_found(&mut found);
    found
}

/// `pairs`: `pairs_by` at `STRONG`.
#[must_use]
pub fn pairs<'a>(
    memories: &[&'a Memory],
    today: &str,
    among: Option<&[String]>,
    budget: Option<&mut Budget>,
) -> Vec<Pair<'a>> {
    pairs_by(
        memories,
        today,
        PairSearch {
            among,
            budget,
            floor: STRONG,
        },
    )
}

/// Whether `live` could refute-contradict `dead`: not recorded as distinct, and written after the refutation.
fn may_refute(live: &Memory, dead: &Memory) -> bool {
    if distinct(live, dead) {
        return false;
    }
    // `dead.refuted or dead.created`: an empty date is as good as none.
    let since = [dead.refuted.as_ref(), dead.created.as_ref()]
        .into_iter()
        .flatten()
        .find(|date| !date.is_empty());
    live.created
        .as_ref()
        .is_some_and(|created| since.is_none_or(|since| created > since))
}

/// `refuted_pairs`: (live, refuted, score): a live memory whose claim and a refuted one's contain each other with
/// at least `STRONG`, unless the two are recorded as distinct or the live one is not strictly newer than the
/// refutation (its `refuted` date, else the refuted memory's `created`). `among` restricts the live memories, in
/// its order; the budget is spent per comparison and stops the search.
#[must_use]
pub fn refuted_pairs<'a>(
    memories: &[&'a Memory],
    today: &str,
    among: Option<&[String]>,
    mut budget: Option<&mut Budget>,
) -> Vec<Pair<'a>> {
    let mut live = live_by_handle(memories, today);
    if let Some(among) = among {
        let by_name: HashMap<&str, &Memory> =
            live.iter().map(|m| (m.handle.as_str(), *m)).collect();
        let mut seen = HashSet::new();
        live = among
            .iter()
            .filter(|h| seen.insert(h.as_str()))
            .filter_map(|h| by_name.get(h.as_str()).copied())
            .collect();
    }
    let mut dead: Vec<&Memory> = memories
        .iter()
        .copied()
        .filter(|m| m.error.is_none() && m.status == "refuted")
        .collect();
    dead.sort_by(|a, b| by_handle(a, b));
    let mut seen: HashMap<&str, (Tokens, Tokens)> = HashMap::new();
    let mut found = Vec::new();
    'live: for a in live {
        let mut mine: Option<(Tokens, Tokens)> = None;
        for r in &dead {
            if !may_refute(a, r) {
                continue;
            }
            if budget.as_mut().is_some_and(|budget| !budget.spend()) {
                break 'live;
            }
            let (tokens_a, terms_a) = mine.get_or_insert_with(|| claim_sets(&a.claim));
            let (tokens_r, terms_r) = seen
                .entry(r.handle.as_str())
                .or_insert_with(|| claim_sets(&r.claim));
            let score = containment(terms_a, tokens_r).max(containment(terms_r, tokens_a));
            if score >= STRONG {
                found.push((a, *r, score));
            }
        }
    }
    sort_found(&mut found);
    found
}

fn claim_sets(claim: &str) -> (Tokens, Tokens) {
    let tokens = token_set(claim);
    let claim_terms = terms(&tokens);
    (tokens, claim_terms)
}

#[cfg(test)]
mod tests {
    use super::{Budget, may_refute, needed};
    use crate::memories::{Memory, Scope};

    fn dated(handle: &str, created: Option<&str>, refuted: Option<&str>) -> Memory {
        let mut memory = Memory::base(Scope::Project, handle);
        memory.created = created.map(String::from);
        memory.refuted = refuted.map(String::from);
        memory
    }

    #[test]
    fn an_empty_refuted_date_falls_back_to_created() {
        let live = dated("live", Some("2026-02-01"), None);
        let dead = dated("dead", Some("2026-03-01"), Some(""));
        assert!(!may_refute(&live, &dead)); // since = created, and live is older
        let dead = dated("dead", Some("2026-01-01"), Some(""));
        assert!(may_refute(&live, &dead));
        let dead = dated("dead", Some(""), Some(""));
        assert!(may_refute(&live, &dead)); // no date at all: any live memory with a creation date
    }

    #[test]
    fn a_floor_above_one_needs_no_more_than_the_claim_has() {
        let tokens = vec![
            ["alpha", "beta", "gamma"]
                .map(String::from)
                .into_iter()
                .collect(),
        ];
        assert!(super::candidates(&tokens, &tokens, 2.0).is_empty());
    }

    #[test]
    fn needed_is_the_smallest_count_reaching_the_floor() {
        assert_eq!(needed(5, 0.6), 3);
        assert_eq!(needed(10, 0.6), 6);
        assert_eq!(needed(2, 0.5), 1);
        assert_eq!(needed(3, 1.0), 3);
    }

    #[test]
    fn a_budget_is_exhausted_only_when_a_comparison_found_it_empty() {
        let mut budget = Budget::new(1);
        assert!(budget.spend());
        assert!(!budget.exhausted);
        assert!(!budget.spend());
        assert!(budget.exhausted);
    }
}
