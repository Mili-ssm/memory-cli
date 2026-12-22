//! The page check: Python's cases (`tests/golden/research/cases.json`) and the hostile ones (a deadline that passes,
//! ports, a page fetched twice). The fetch is a closure here, which only this module can use.

use super::*;
use crate::config::Env;
use crate::py::json::value::parse_value;
use crate::research::gate::{Chosen, Note, Origin, Scope, load_terms, question_problem, web_input};
use crate::research::items::item_ids;
use serde_json::{Value, json};
use std::cell::Cell;
use std::path::Path;
use std::time::Duration;

fn cases() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/research/cases.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("the golden file is JSON")
}

fn text(value: &Value) -> &str {
    value.as_str().expect("text")
}

fn list(value: &Value) -> &[Value] {
    value.as_array().expect("a list")
}

fn pv(value: &Value) -> PyValue {
    parse_value(&value.to_string())
        .expect("held")
        .expect("json")
}

fn jv(value: &PyValue) -> Value {
    use crate::py::json::Mode;
    serde_json::from_str(&value.dumps(Mode::AsciiSurrogateEscape)).expect("JSON")
}

fn list_of(value: &Value) -> Vec<PyValue> {
    list(value).iter().map(pv).collect()
}

fn items_of_the_rows() -> Vec<(String, Item)> {
    let none = load_terms(&Env::from_pairs([("XDG_CONFIG_HOME", "/nonexistent/none")]));
    let question = question_problem("How many folding cycles does the gadget survive?", &none)
        .expect("cleared")
        .text;
    let offered = Note {
        handle: "attention-replaces-recurrence".to_owned(),
        claim: "The invented gadget survives ten thousand folding cycles".to_owned(),
        scope: Scope::Global,
        origin: Origin::Other,
        chosen: Chosen::ByMemoryStep,
    };
    item_ids(&web_input(&question, &[offered], &none).items)
}

fn entry_json(e: &Entry) -> Value {
    json!({
        "item": e.item, "url": e.url, "passages": e.passages,
        "stance": if e.stance == Stance::Supports { "supports" } else { "contradicts" },
        "source_kind": match e.source_kind {
            SourceKind::Official => "official", SourceKind::Paper => "paper", SourceKind::Other => "other",
        },
    })
}

fn far() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

#[test]
fn rows_are_checked_as_python_checks_them() {
    let golden = cases();
    for case in list(&golden["check_rows"]) {
        let rows = list_of(&case["rows"]);
        let served = &case["served"];
        let mut fetch = |url: &str, _: Instant| match &served[url] {
            Value::String(page) => Ok(page.clone()),
            Value::Array(error) => {
                let message = text(&error[1]).to_owned();
                Err(match text(&error[0]) {
                    "refused" => PageError::Refused(message),
                    "not_checked" => PageError::NotChecked(message),
                    _ => PageError::Failed(message),
                })
            }
            other => panic!("{other}"),
        };
        let max_urls = usize::try_from(case["max_urls"].as_u64().expect("n")).expect("small");
        let got = check_with(
            &rows,
            &items_of_the_rows(),
            &mut fetch,
            &Instant::now,
            far(),
            max_urls,
        );
        let name = &case["name"];
        assert_eq!(
            Value::Array(got.entries.iter().map(entry_json).collect()),
            case["entries"],
            "{name}"
        );
        let pages: Vec<Value> = got.pages.iter().map(|(u, t)| json!([u, t])).collect();
        assert_eq!(Value::Array(pages), case["pages"], "{name}");
        let dropped: Vec<Value> = got
            .dropped
            .iter()
            .map(|d| json!({"row": jv(&d.row), "reason": d.reason}))
            .collect();
        assert_eq!(Value::Array(dropped), case["dropped"], "{name}");
    }
}

const PAGE: &str =
    "intro\n\nThe invented gadget survives ten thousand folding cycles in the lab\n\nmore";

#[test]
fn a_page_is_fetched_once_and_only_for_the_allowed_urls() {
    let golden = cases();
    for name in ["reasons", "caps", "row limit"] {
        let case = list(&golden["check_rows"])
            .iter()
            .find(|c| c["name"] == name)
            .expect("case");
        let mut calls: Vec<String> = Vec::new();
        let mut fetch = |url: &str, _: Instant| {
            calls.push(url.to_owned());
            Ok::<_, PageError>(format!("{PAGE}\n\n{url}"))
        };
        let max_urls = usize::try_from(case["max_urls"].as_u64().expect("n")).expect("small");
        let _ = check_with(
            &list_of(&case["rows"]),
            &items_of_the_rows(),
            &mut fetch,
            &Instant::now,
            far(),
            max_urls,
        );
        let want: Vec<&str> = list(&case["calls"]).iter().map(text).collect();
        assert!(calls.len() <= max_urls, "{name}");
        assert!(
            calls.iter().all(|c| want.contains(&c.as_str())),
            "{name}: {calls:?}"
        );
    }
}

fn rows_for(urls: &[&str]) -> Vec<PyValue> {
    urls.iter()
        .map(|url| {
            pv(&json!({"item": "c1", "url": url, "stance": "supports", "source_kind": "other"}))
        })
        .collect()
}

#[test]
fn a_check_past_its_deadline_fetches_nothing_more_and_says_not_checked() {
    let calls = Cell::new(0);
    let mut fetch = |_: &str, _: Instant| {
        calls.set(calls.get() + 1);
        Ok::<_, PageError>(PAGE.to_owned())
    };
    // the clock reads before the deadline once (the first page), then after it
    let start = Instant::now();
    let until = start + Duration::from_secs(10);
    let reads = Cell::new(0);
    let now = || {
        reads.set(reads.get() + 1);
        if reads.get() == 1 {
            start
        } else {
            until + Duration::from_secs(1)
        }
    };
    let rows = rows_for(&[
        "http://one.example/a",
        "http://two.example/b",
        "http://three.example/c",
    ]);
    let got = check_with(&rows, &items_of_the_rows(), &mut fetch, &now, until, 5);
    assert_eq!(calls.get(), 1, "only the page fetched before the deadline");
    assert_eq!(got.entries.len(), 1);
    assert_eq!(got.pages.len(), 1);
    assert_eq!(got.dropped.len(), 2);
    assert!(
        got.dropped
            .iter()
            .all(|d| d.reason == "not checked: the page check ran out of time")
    );
}

#[test]
fn the_fetch_is_told_the_deadline() {
    let until = far();
    let seen = Cell::new(None);
    let mut fetch = |_: &str, got: Instant| {
        seen.set(Some(got));
        Ok::<_, PageError>(PAGE.to_owned())
    };
    let rows = rows_for(&["http://one.example/a"]);
    let _ = check_with(
        &rows,
        &items_of_the_rows(),
        &mut fetch,
        &Instant::now,
        until,
        5,
    );
    assert_eq!(seen.get(), Some(until));
}

#[test]
fn only_ports_80_and_443_are_fetched() {
    let calls = Cell::new(0);
    let mut fetch = |_: &str, _: Instant| {
        calls.set(calls.get() + 1);
        Ok::<_, PageError>(PAGE.to_owned())
    };
    let rows = rows_for(&[
        "http://a.example:8080/x",
        "https://b.example:443/x",
        "http://c.example:80@d.example:22/x",
        "http://e.example/x",
    ]);
    let got = check_with(
        &rows,
        &items_of_the_rows(),
        &mut fetch,
        &Instant::now,
        far(),
        5,
    );
    assert_eq!(calls.get(), 2, "the two that name no other port");
    let refused: Vec<&str> = got.dropped.iter().map(|d| d.reason.as_str()).collect();
    assert_eq!(
        refused,
        ["fetch refused: only ports 80 and 443 are fetched"; 2]
    );
}

#[test]
fn a_url_the_owner_named_is_not_held_to_ports_80_and_443_but_the_others_are() {
    let calls = Cell::new(0);
    let mut fetch = |_: &str, _: Instant| {
        calls.set(calls.get() + 1);
        Ok::<_, PageError>(PAGE.to_owned())
    };
    let rows = rows_for(&["http://a.example:8080/x", "http://b.example:8080/x"]);
    let named = |url: &str| url.contains("a.example");
    let got = check_waiving(
        &rows,
        &items_of_the_rows(),
        &mut fetch,
        &Instant::now,
        &named,
        far(),
        5,
    );
    assert_eq!(calls.get(), 1);
    assert_eq!(got.dropped.len(), 1);
    assert_eq!(
        got.dropped[0].reason,
        "fetch refused: only ports 80 and 443 are fetched"
    );
}
