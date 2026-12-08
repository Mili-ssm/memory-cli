use super::finish::check;
use super::log::{Settling, line};
use super::rows::{Judge, Verdict};
use crate::memories::{Memory, Outcome, Scope, parse_text};
use crate::session::settle::found::pending;
use crate::session::settle::state::{Json, State};
use std::collections::HashSet;

const TODAY: &str = "2026-12-08";

fn record(handle: &str, claim: &str, created: &str) -> Memory {
    let text =
        format!("---\nkind: lesson\nclaim: {claim}\ncreated: {created}\nobserved: 2\n---\nBody.\n");
    parse_text(Scope::Global, handle, &text)
}

fn row(a: &str, b: &str, decision: &str, reason: &str) -> Json {
    let text = |value: &str| Json::Str(value.to_owned());
    Json::Obj(vec![
        ("a".to_owned(), text(a)),
        ("b".to_owned(), text(b)),
        ("decision".to_owned(), text(decision)),
        ("reason".to_owned(), text(reason)),
    ])
}

/// Three pairs: `old-m`/`new-m` can merge, `old-f`/`new-f` differ in a number, `a`/`b` have one date.
fn memories() -> Vec<Memory> {
    vec![
        record("old-m", "Cache the build output between runs", "2026-11-01"),
        record(
            "new-m",
            "Cache the build output between runs always",
            "2026-11-02",
        ),
        record("old-f", "Use 3 retries for the upload step", "2026-11-01"),
        record("new-f", "Use 5 retries for the upload step", "2026-11-04"),
        record("a", "Review the release notes before tagging", "2026-11-05"),
        record(
            "b",
            "Review the release notes before tagging again",
            "2026-11-05",
        ),
    ]
}

fn judged() -> HashSet<String> {
    ["old-m", "old-f"].into_iter().map(str::to_owned).collect()
}

fn verdict(raw: &Json, touched: &[&str]) -> Result<String, Outcome> {
    let memories = memories();
    let judged = judged();
    let set: HashSet<&str> = judged.iter().map(String::as_str).collect();
    let listing = pending(&memories, &set, TODAY);
    let judge = Judge::new(&memories, &listing, judged.clone(), None);
    let touched = touched.iter().map(|handle| (*handle).to_owned()).collect();
    match judge.judge(1, raw, &touched, &mut |_| Ok(()))? {
        Verdict::Refused(text) | Verdict::Nothing(_, text) => Ok(text),
        Verdict::Merge(merge) => Ok(format!(
            "merge {} into {} ({})",
            merge.drop.handle, merge.keep.handle, merge.observed
        )),
    }
}

#[test]
fn a_merge_keeps_the_newer_record_and_sums_the_observations() {
    let merge = verdict(&row("m:old-m", " new-m", "merge", "same"), &[]);
    assert_eq!(merge.expect("judged"), "merge old-m into new-m (4)");
}

#[test]
fn every_refusal_is_worded_as_python_words_it() {
    let refused = |a, b, decision, reason, touched: &[&str]| {
        verdict(&row(a, b, decision, reason), touched).expect("judged")
    };
    let want = |why: &str| format!("refused\trow 1\t{why}");
    assert_eq!(
        refused("old-m", "new-m", "maybe", "r", &[]),
        want("decision must be one of merge, supersede, distinct, nothing")
    );
    assert_eq!(
        refused("old-m", "old-f", "nothing", "", &[]),
        want("m:old-m and m:old-f are not a pair waiting for a decision")
    );
    assert_eq!(
        refused("old-m", "new-m", "merge", "r", &["new-m"]),
        want("one of the memories was already changed by an earlier row")
    );
    assert_eq!(
        refused("old-m", "new-m", "merge", "", &[]),
        want("a reason is needed")
    );
    assert_eq!(
        refused("old-f", "new-f", "merge", "r", &[]),
        want(
            "the claims differ in 3, 5: they may be opposites or different versions; only supersede, distinct or nothing are allowed"
        )
    );
    assert_eq!(
        refused("a", "b", "merge", "r", &[]),
        want(
            "cannot tell which is newer (same creation date, both or neither judged): only distinct or nothing are allowed"
        )
    );
    assert_eq!(
        verdict(&Json::List(Vec::new()), &[]).expect("judged"),
        want("a row needs a, b, decision and reason as text")
    );
    assert_eq!(
        refused("old-f", "new-f", "nothing", "", &[]),
        "applied\trow 1\tnothing: m:old-f and m:new-f left as they are"
    );
}

#[test]
fn a_supersede_or_a_distinct_row_is_python_s_and_so_is_a_reason_the_scans_refuse() {
    for decision in ["supersede", "distinct"] {
        let outcome = verdict(&row("old-m", "new-m", decision, "r"), &[]);
        assert!(matches!(outcome, Err(Outcome::Defer(_))), "{decision}");
    }
    let memories = memories();
    let judged = judged();
    let set: HashSet<&str> = judged.iter().map(String::as_str).collect();
    let listing = pending(&memories, &set, TODAY);
    let judge = Judge::new(&memories, &listing, judged.clone(), None);
    let mut hit = |_: &str| Err(Outcome::Defer("a hit".to_owned()));
    let outcome = judge.judge(
        1,
        &row("old-m", "new-m", "merge", "r"),
        &HashSet::new(),
        &mut hit,
    );
    assert!(matches!(outcome, Err(Outcome::Defer(_))));
}

#[test]
fn a_log_line_is_json_dumps_without_ascii_escapes_in_the_key_order_of_the_dict() {
    let (older, newer) = (
        record("old", &format!("Älter {}", "x".repeat(80)), "2026-11-01"),
        record("new", "Newer  claim", "2026-11-02"),
    );
    let entry = Settling {
        seq: 3,
        date: TODAY,
        decision: "merge",
        older: &older,
        newer: &newer,
        reason: "é \"q\"",
        files: vec![("new".to_owned(), "b1".to_owned(), "a1".to_owned())],
        partial: true,
    };
    let cut = format!("Älter {}…", "x".repeat(63));
    assert_eq!(
        line(&entry),
        format!(
            "{{\"seq\": 3, \"date\": \"2026-12-08\", \"decision\": \"merge\", \"older\": \"old\", \"newer\": \"new\", \"reason\": \"é \\\"q\\\"\", \"files\": {{\"new\": {{\"before\": \"b1\", \"after\": \"a1\"}}}}, \"claims\": {{\"older\": \"{cut}\", \"newer\": \"Newer claim\"}}, \"partial\": true}}\n"
        )
    );
}

#[test]
fn a_state_whose_offers_this_port_cannot_read_is_python_s() {
    let state = |tail: &str| {
        State::parse(&format!("{{\"judged\": [], \"offered_pairs\": []{tail}}}")).expect("a state")
    };
    assert!(check(&state("")).is_ok());
    assert!(check(&state(", \"offers\": {\"a|b\": 1}")).is_ok());
    for odd in [
        ", \"offers\": {\"a|b\": 1.5}",
        ", \"offers\": [1]",
        ", \"offered\": [1]",
        ", \"offered_pairs\": [[\"a\", 1]]",
    ] {
        let tail = odd.replace(", \"offered_pairs\": [[\"a\", 1]]", "");
        let text = if odd.contains("offered_pairs") {
            "{\"judged\": [], \"offered_pairs\": [[\"a\", 1]]}".to_owned()
        } else {
            format!("{{\"judged\": [], \"offered_pairs\": []{tail}}}")
        };
        let state = State::parse(&text).expect("a state");
        assert!(check(&state).is_err(), "{odd}");
    }
}
