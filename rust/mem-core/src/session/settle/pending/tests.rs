use super::offer;
use crate::memories::{Memory, Scope, parse_text};
use crate::py::json::Mode;
use crate::session::settle::found::{Found, json, pair_key, pending, text, unjudged};
use crate::session::settle::state::State;
use std::collections::HashSet;

fn record(handle: &str, claim: &str, created: &str, extra: &str) -> Memory {
    let text = format!(
        "---\nkind: lesson\nclaim: {claim}\ncreated: {created}\nobserved: 2\n{extra}---\nBody.\n"
    );
    parse_text(Scope::Global, handle, &text)
}

fn found(number: usize, newer: Option<&str>, flagged: &[&str]) -> Found {
    Found {
        number,
        a: "a".into(),
        b: "b".into(),
        claim_a: "Use \"x\" é".into(),
        claim_b: "Use y".into(),
        newer: newer.map(str::to_owned),
        flagged: flagged.iter().map(|w| (*w).to_owned()).collect(),
    }
}

#[test]
fn the_state_is_written_as_json_dumps_does() {
    let state = State::first_use(&["a".to_owned(), "é\u{1f600}\"".to_owned()]);
    assert_eq!(
        state.dumps(),
        r#"{"judged": ["a", "\u00e9\ud83d\ude00\""], "last_apply": null, "acked": 0, "offered": null}"#
    );
}

#[test]
fn a_state_keeps_its_keys_in_order_and_floats_as_python_prints_them() {
    let text =
        r#"{"judged": ["a"], "last_apply": 1796544000.25, "acked": 3, "x": {"b": 1, "a": [1.5]}}"#;
    let mut state = State::parse(text).expect("a state");
    assert_eq!(state.dumps(), text);
    state.set("acked", crate::py::json::value::PyValue::Int(4));
    state.set("new", crate::py::json::value::PyValue::Null);
    assert!(
        state
            .dumps()
            .ends_with(r#""acked": 4, "x": {"b": 1, "a": [1.5]}, "new": null}"#)
    );
}

#[test]
fn a_state_python_reads_is_written_back_as_python_writes_it() {
    for (text, written) in [
        (
            r#"{"judged": [], "x": true, "y": NaN, "z": -Infinity, "w": 1e400}"#,
            r#"{"judged": [], "x": true, "y": NaN, "z": -Infinity, "w": Infinity}"#,
        ),
        (
            r#"{"judged": [], "acked": 18446744073709551615, "n": -0, "f": 1e2, "g": -0.0, "h": 1E-7}"#,
            r#"{"judged": [], "acked": 18446744073709551615, "n": 0, "f": 100.0, "g": -0.0, "h": 1e-07}"#,
        ),
        (
            r#"{"judged": ["a"], "a": 1, "judged": ["b"], "a": 2}"#,
            r#"{"judged": ["b"], "a": 2}"#,
        ),
    ] {
        let state = State::parse(text).expect("a state");
        assert_eq!(state.dumps(), written, "{text}");
    }
}

#[test]
fn a_state_this_port_does_not_hold_is_unreadable() {
    for text in [
        "",
        "[]",
        r#"{"judged": "x"}"#,
        r#"{"judged": [1]}"#,
        r#"{"judged": [], "acked": 123456789012345678901234567890123456789012345}"#,
        r#"{"judged": ["\ud800"]}"#,
        r#"{"judged": []} x"#,
    ] {
        assert!(State::parse(text).is_err(), "{text:?}");
    }
}

#[test]
fn the_pairs_follow_the_new_side_and_skip_the_settled_ones() {
    let memories = [
        record(
            "old-one",
            "Cache the build output between runs",
            "2026-11-01",
            "",
        ),
        record(
            "new-one",
            "Cache the build output between runs always",
            "2026-11-02",
            "",
        ),
        record(
            "web-one",
            "Cache the build output between runs often",
            "2026-11-09",
            "origin: web\n",
        ),
    ];
    let judged: HashSet<&str> = ["old-one"].into_iter().collect();
    let pairs = pending(&memories, &judged, "2026-12-06");
    assert!(pairs.len() >= 2, "{pairs:?}");
    let first = &pairs[0];
    assert_eq!(first.number, 1);
    // the record not yet judged is the newer
    let pair = pairs
        .iter()
        .find(|p| p.a == "new-one" && p.b == "old-one")
        .expect("the pair");
    assert_eq!(pair.newer.as_deref(), Some("new-one"));
    // a web record as the newer side cannot be told
    let web = pairs
        .iter()
        .find(|p| p.a == "new-one" && p.b == "web-one")
        .expect("the pair");
    assert_eq!(web.newer, None);
    assert_eq!(
        unjudged(&memories, &judged),
        ["new-one".to_owned(), "web-one".to_owned()]
    );
}

#[test]
fn the_listing_is_printed_as_python_prints_it() {
    let pairs = [found(1, Some("a"), &[]), found(2, None, &["not"])];
    assert_eq!(
        text(&pairs),
        "pair 1  newer: m:a\n  m:a\tUse \"x\" é\n  m:b\tUse y\n\
         pair 2  newer: m:None  flagged: not\n  m:a\tUse \"x\" é\n  m:b\tUse y\n"
    );
    assert_eq!(json(&[]), "[]\n");
    assert_eq!(
        json(&pairs),
        "[\n {\n  \"pair\": 1,\n  \"a\": \"a\",\n  \"b\": \"b\",\n  \"claim_a\": \"Use \\\"x\\\" é\",\n  \"claim_b\": \"Use y\",\n  \"newer\": \"a\",\n  \"flagged_words\": []\n },\n {\n  \"pair\": 2,\n  \"a\": \"a\",\n  \"b\": \"b\",\n  \"claim_a\": \"Use \\\"x\\\" é\",\n  \"claim_b\": \"Use y\",\n  \"newer\": null,\n  \"flagged_words\": [\n   \"not\"\n  ]\n }\n]\n"
    );
}

#[test]
fn an_offer_counts_one_more_for_each_pair_and_none_found_judges_everything() {
    let state =
        State::parse(r#"{"judged": ["b"], "offers": {"a|b": 1}, "last_apply": null, "acked": 0}"#)
            .expect("a state");
    let one = [found(1, Some("a"), &[])];
    let set = offer(&state, &one, vec!["a".into()], 5.0).expect("offer");
    let keys: Vec<_> = set.iter().map(|(key, _)| *key).collect();
    assert_eq!(keys, ["offered", "offered_pairs", "offers"]);
    assert_eq!(pair_key("b", "a"), "a|b");
    let mut after = state.clone();
    for (key, value) in set {
        after.set(key, value);
    }
    assert!(after.dumps().contains(r#""offers": {"a|b": 2}"#));
    let none = offer(&state, &[], vec!["a".into()], 5.5).expect("offer");
    let mut after = state;
    for (key, value) in none {
        after.set(key, value);
    }
    assert_eq!(
        after.dumps(),
        r#"{"judged": ["a", "b"], "offers": {}, "last_apply": 5.5, "acked": 0, "offered": null, "offered_pairs": null}"#
    );
}

#[test]
fn an_offer_count_is_read_as_python_int_reads_it() {
    for (count, next) in [
        ("\"1\"", Some(2)),
        ("\" -7_0 \"", Some(-69)),
        ("1.5", Some(2)),
        ("-1.9", Some(0)),
        ("true", Some(2)),
        ("\"x\"", None),
        ("null", None),
        ("[1]", None),
        ("NaN", None),
        ("Infinity", None),
        ("1e39", None),
        ("99999999999999999999999999999999999999999", None),
    ] {
        let text = format!(r#"{{"judged": [], "offers": {{"a|b": {count}}}}}"#);
        let state = State::parse_wide(&text).expect("a state");
        let made = offer(&state, &[found(1, None, &[])], Vec::new(), 1.0);
        match next {
            Some(next) => {
                let offered = made.expect("an offer");
                let offers = offered
                    .iter()
                    .find(|(key, _)| *key == "offers")
                    .expect("offers");
                assert_eq!(
                    offers.1.dumps(Mode::Ascii),
                    format!(r#"{{"a|b": {next}}}"#),
                    "{count}"
                );
            }
            None => assert!(made.is_err(), "{count}"),
        }
    }
    let state = State::parse(r#"{"judged": [], "offers": [1]}"#).expect("a state");
    assert!(offer(&state, &[found(1, None, &[])], Vec::new(), 1.0).is_err());
}
