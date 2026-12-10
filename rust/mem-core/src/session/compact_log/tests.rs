use super::check;
use crate::config::Env;
use serde_json::{Map, Value, json};
use std::time::Instant;

fn data(value: &Value) -> Map<String, Value> {
    value.as_object().expect("an object").clone()
}

fn run(summary: &Value, extra: &[(&str, Value)]) -> (String, Option<String>) {
    let dir = tempfile::tempdir().expect("temp dir");
    let data_dir = dir.path().to_str().expect("utf-8").to_owned();
    let env = Env::from_pairs([("MEM_DATA", data_dir.as_str())]);
    let mut payload = data(&json!({ "compact_summary": summary }));
    payload.extend(extra.iter().map(|(k, v)| ((*k).to_owned(), v.clone())));
    let out = check(&payload, &env, dir.path(), Instant::now(), true).expect("decided");
    let log = std::fs::read_to_string(dir.path().join("hooks/log.jsonl")).ok();
    (out, log)
}

#[test]
fn a_summary_without_a_block_is_told_so_and_logged() {
    let (out, log) = run(
        &json!("done"),
        &[("trigger", json!("auto")), ("session_id", json!("s-1"))],
    );
    assert!(out.starts_with("The summary has no handoff block"));
    let log = log.expect("a log line");
    let end = if cfg!(windows) { "\r\n" } else { "\n" };
    assert!(log.contains("\"hook\": \"post-compact\", \"trigger\": \"auto\", \"session\": \"s-1\", \"chars\": 4, \"marker\": false, \"handoff\": [], \"plan_named\": false, \"unrecorded\": 0, \"mismatches\": 1, \"ms\": "));
    assert!(log.ends_with(&format!("}}{end}")));
}

#[test]
fn unknown_trigger_and_session_are_null_and_items_are_nudged() {
    let (out, log) = run(
        &json!("HANDOFF\ntask: t\nplan: no plan\nnot yet recorded: a\n"),
        &[("trigger", json!("x")), ("session_id", json!("bad id"))],
    );
    assert_eq!(
        out,
        "The summary lists 1 item marked \"not yet recorded\": record each with mem remember before you continue."
    );
    assert!(
        log.expect("log")
            .contains("\"trigger\": null, \"session\": null")
    );
}

#[test]
fn no_summary_string_prints_and_logs_nothing() {
    for summary in [json!(1), json!(null)] {
        assert_eq!(run(&summary, &[]), (String::new(), None));
    }
}

#[test]
fn an_undecided_summary_logs_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let data_dir = dir.path().to_str().expect("utf-8").to_owned();
    let env = Env::from_pairs([("MEM_DATA", data_dir.as_str())]);
    let payload = data(&json!({ "compact_summary": "HANDOFF\nplan: x.md\u{5d0}" }));
    assert!(check(&payload, &env, dir.path(), Instant::now(), true).is_err());
    assert!(!dir.path().join("hooks").exists());
}
