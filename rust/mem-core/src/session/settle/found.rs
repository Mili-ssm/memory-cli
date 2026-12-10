//! The look-alike pairs a settle run is asked to judge (`verdicts.pending`) and how `mem settle pending` prints them.

use super::state::sorted_unique;
use crate::files::code_points;
use crate::memories::{Memory, PairSearch, flagged_words, pairs_by, quarantined};
use crate::py::json::{Mode, write_string};
use crate::py::squash;
use std::collections::HashSet;
use std::fmt::Write as _;

/// `verdicts.PAIR_FLOOR`: settling looks lower than the curation queue (the model judges every pair shown).
const PAIR_FLOOR: f64 = 0.4;
/// `datetime.date.min`, the date of a record with none.
const NO_DATE: &str = "0001-01-01";

/// One pair of the listing: the keys Python's dict holds, in its order.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::session::settle) struct Found {
    pub(in crate::session::settle) number: usize,
    pub(in crate::session::settle) a: String,
    pub(in crate::session::settle) b: String,
    pub(in crate::session::settle) claim_a: String,
    pub(in crate::session::settle) claim_b: String,
    pub(in crate::session::settle) newer: Option<String>,
    pub(in crate::session::settle) flagged: Vec<String>,
}

/// `_counts_as_new`: not judged, live, not from a pipeline or the web, not in quarantine.
fn counts_as_new(memory: &Memory, judged: &HashSet<&str>, today: &str) -> bool {
    !judged.contains(memory.handle.as_str())
        && memory.is_live(today)
        && !matches!(memory.origin, Some("pipeline" | "web"))
        && !quarantined(memory)
}

/// `newer_first`: the handle of the newer side, or `None` when it cannot be told: the side not yet judged is the
/// newer, else the later `created`, the same date is undecidable; a newer side from the web or a pipeline is never
/// the one that stays.
pub(in crate::session::settle) fn newer_of<'a>(
    a: &'a Memory,
    b: &'a Memory,
    judged: &HashSet<&str>,
) -> Option<&'a Memory> {
    let (a_judged, b_judged) = (
        judged.contains(a.handle.as_str()),
        judged.contains(b.handle.as_str()),
    );
    let newer = if a_judged == b_judged {
        let (da, db) = (
            a.created.as_deref().unwrap_or(NO_DATE),
            b.created.as_deref().unwrap_or(NO_DATE),
        );
        match da.cmp(db) {
            std::cmp::Ordering::Equal => return None,
            std::cmp::Ordering::Greater => a,
            std::cmp::Ordering::Less => b,
        }
    } else if a_judged {
        b
    } else {
        a
    };
    (!matches!(newer.origin, Some("pipeline" | "web"))).then_some(newer)
}

/// `verdicts.pending`: the pairs of live global memories where one side is new, best first.
pub(in crate::session::settle) fn pending(
    memories: &[Memory],
    judged: &HashSet<&str>,
    today: &str,
) -> Vec<Found> {
    let all: Vec<&Memory> = memories.iter().collect();
    let search = PairSearch {
        among: None,
        budget: None,
        floor: PAIR_FLOOR,
    };
    let mut found = Vec::new();
    for (a, b, _) in pairs_by(&all, today, search) {
        if quarantined(a) || quarantined(b) {
            continue;
        }
        if !(counts_as_new(a, judged, today) || counts_as_new(b, judged, today)) {
            continue;
        }
        found.push(Found {
            number: found.len() + 1,
            a: a.handle.clone(),
            b: b.handle.clone(),
            claim_a: squash(&a.claim),
            claim_b: squash(&b.claim),
            newer: newer_of(a, b, judged).map(|newer| newer.handle.clone()),
            flagged: flagged_words(&a.claim, &b.claim),
        });
    }
    found
}

/// `_unjudged_stems`: the stems not judged and not in quarantine, sorted.
pub(in crate::session::settle) fn unjudged(
    memories: &[Memory],
    judged: &HashSet<&str>,
) -> Vec<String> {
    sorted_unique(
        memories
            .iter()
            .filter(|memory| !judged.contains(memory.handle.as_str()) && !quarantined(memory))
            .map(|memory| memory.handle.clone())
            .collect(),
    )
}

/// `_key`: the two handles in code point order, joined by `|`.
pub(in crate::session::settle) fn pair_key(a: &str, b: &str) -> String {
    let (first, second) = sides(a, b);
    format!("{first}|{second}")
}

/// `sorted((a, b))`.
pub(in crate::session::settle) fn sides<'a>(a: &'a str, b: &'a str) -> (&'a str, &'a str) {
    if code_points(a).cmp(code_points(b)).is_gt() {
        (b, a)
    } else {
        (a, b)
    }
}

/// The text listing of `_settle_pending`: two claim lines under a header line per pair.
pub(in crate::session::settle) fn text(found: &[Found]) -> String {
    let mut out = String::new();
    for pair in found {
        let flagged = if pair.flagged.is_empty() {
            String::new()
        } else {
            format!("  flagged: {}", pair.flagged.join(", "))
        };
        let newer = pair.newer.as_deref().unwrap_or("None");
        let _ = writeln!(
            out,
            "pair {}  newer: m:{newer}{flagged}\n  m:{}\t{}\n  m:{}\t{}",
            pair.number, pair.a, pair.claim_a, pair.b, pair.claim_b
        );
    }
    out
}

/// `json.dumps(found, ensure_ascii=False, indent=1)` and the newline `print` adds.
pub(in crate::session::settle) fn json(found: &[Found]) -> String {
    if found.is_empty() {
        return "[]\n".to_owned();
    }
    let string = |value: &str| {
        let mut out = String::new();
        write_string(&mut out, value, Mode::Utf8);
        out
    };
    let items: Vec<String> = found
        .iter()
        .map(|pair| {
            let newer = pair.newer.as_deref().map_or("null".to_owned(), string);
            let flagged = if pair.flagged.is_empty() {
                "[]".to_owned()
            } else {
                let words: Vec<String> = pair
                    .flagged
                    .iter()
                    .map(|word| format!("   {}", string(word)))
                    .collect();
                format!("[\n{}\n  ]", words.join(",\n"))
            };
            format!(
                " {{\n  \"pair\": {},\n  \"a\": {},\n  \"b\": {},\n  \"claim_a\": {},\n  \"claim_b\": {},\n  \"newer\": {newer},\n  \"flagged_words\": {flagged}\n }}",
                pair.number,
                string(&pair.a),
                string(&pair.b),
                string(&pair.claim_a),
                string(&pair.claim_b),
            )
        })
        .collect();
    format!("[\n{}\n]\n", items.join(",\n"))
}
