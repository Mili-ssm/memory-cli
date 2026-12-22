//! The pure core of the lessons digest against what Python 3.12 gave for seeded random lessons, stored digests,
//! state files and model answers (`tests/golden/digest/cases.json`, made by `generate.py` beside it).

use mem_core::memories::rules::{
    Digest, DigestState, Heading, Proposal, Verdict, Work, blocks, decide, heading_key,
    heading_problem, line_key, line_problem, pairs, pruned, read_digest, topics_of, validate,
    verdicts_of, work, write_digest,
};
use mem_core::memories::{KINDS, Memory, ORIGINS, STATUSES, Scope, WEIGHTS};
use mem_core::py::json::Mode;
use mem_core::py::json::value::{PyValue, parse_value_state};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::OnceLock;

fn cases() -> &'static Value {
    static CASES: OnceLock<Value> = OnceLock::new();
    CASES.get_or_init(|| {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/golden/digest/cases.json"
        );
        serde_json::from_str(&std::fs::read_to_string(path).expect("the golden file"))
            .expect("JSON")
    })
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().expect("a list")
}

fn text(v: &Value) -> &str {
    v.as_str().expect("a string")
}

fn word(row: &Value, field: &str, words: &[&'static str]) -> Option<&'static str> {
    let value = row.get(field)?.as_str()?;
    Some(
        words
            .iter()
            .copied()
            .find(|w| *w == value)
            .expect("a word of the vocabulary"),
    )
}

fn memory(row: &Value) -> Memory {
    let opt = |field: &str| row.get(field).and_then(Value::as_str).map(str::to_owned);
    let mut m = Memory::base(Scope::Global, text(&row["handle"]));
    m.kind = word(row, "kind", &KINDS).expect("kind");
    m.claim = opt("claim").expect("claim");
    m.created = opt("created");
    m.status = word(row, "status", &STATUSES).expect("status");
    m.context = opt("context");
    m.short = opt("short");
    m.topic = opt("topic");
    m.load = word(row, "load", &["no", "index"]);
    m.origin = word(row, "origin", &ORIGINS);
    m.weight = word(row, "weight", &WEIGHTS);
    m.owner_confirmed = opt("owner_confirmed");
    m
}

fn value(raw: &Value) -> PyValue {
    parse_value_state(text(raw)).expect("held").expect("JSON")
}

/// The digest a file with this text reads as.
fn digest(raw: &str) -> Digest {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::write(folder.path().join("rules-digest.json"), raw).expect("written");
    read_digest(Some(folder.path())).expect("read")
}

fn handles(lessons: &[&Memory]) -> Value {
    lessons.iter().map(|m| m.handle.as_str()).collect()
}

fn work_row(w: &Work<'_>) -> Value {
    let (state, heading) = match &w.heading {
        Heading::Keep(text) => ("keep", Some(text)),
        Heading::Write => ("write", None),
    };
    json!({
        "topic": w.topic,
        "lessons": handles(&w.lessons),
        "heading_state": state,
        "heading": heading,
        "write": handles(&w.write),
        "keep": w.keep,
    })
}

fn proposal_rows(proposed: &HashMap<String, Proposal>) -> Value {
    let rows: Map<String, Value> = proposed
        .iter()
        .map(|(topic, p)| {
            (
                topic.clone(),
                json!({"heading": p.heading, "lines": p.lines}),
            )
        })
        .collect();
    Value::Object(rows)
}

fn verdict_rows(verdicts: &HashMap<String, Verdict>) -> Value {
    let rows: Map<String, Value> = verdicts
        .iter()
        .map(|(id, v)| {
            let row = json!({"fits": v.fits, "faithful": v.faithful, "reason": v.reason});
            (id.clone(), row)
        })
        .collect();
    Value::Object(rows)
}

fn dumps(state: &DigestState) -> String {
    state.to_value().dumps(Mode::Ascii)
}

#[test]
fn what_a_run_asks_for_is_pythons() {
    let today = text(&cases()["today"]);
    for (i, case) in list(&cases()["worlds"]).iter().enumerate() {
        let lessons: Vec<Memory> = list(&case["lessons"]).iter().map(memory).collect();
        let topics = topics_of(&lessons, today);
        let found: Map<String, Value> = topics
            .iter()
            .map(|(t, ls)| (t.clone(), handles(ls)))
            .collect();
        assert_eq!(Value::Object(found), case["topics"], "topics {i}");
        let stored = digest(text(&case["digest"]));
        assert_eq!(stored.to_json(), text(&case["digest"]), "file {i}");
        for (topic, ls) in &topics {
            let mut keys = vec![heading_key(topic, ls).expect("hashable")];
            keys.extend(ls.iter().map(|m| line_key(m, ls).expect("hashable")));
            assert_eq!(json!(keys), case["keys"][topic], "keys {i} {topic}");
            let heading = stored.heading(topic, ls).expect("hashable");
            assert_eq!(json!(heading), case["headings"][topic], "heading {i}");
            let lines: Vec<Option<&str>> = ls
                .iter()
                .map(|m| stored.line(topic, m, ls).expect("hashable"))
                .collect();
            assert_eq!(json!(lines), case["lines"][topic], "lines {i}");
        }
        let state = DigestState::from_value(&value(&case["state"]));
        let works = work(&topics, &stored, &state).expect("hashable");
        let rows: Value = works.iter().map(work_row).collect();
        assert_eq!(rows, case["work"], "work {i}");
        assert_eq!(blocks(&works), text(&case["blocks"]), "blocks {i}");
        let (early, early_state) = pruned(&stored, &state, &topics).expect("hashable");
        assert_eq!(early.to_json(), text(&case["early"]), "pruned {i}");
        assert_eq!(dumps(&early_state), text(&case["early_state"]), "state {i}");
    }
}

#[test]
fn the_answers_and_the_ruling_are_pythons() {
    let today = text(&cases()["today"]);
    for (i, case) in list(&cases()["worlds"]).iter().enumerate() {
        let lessons: Vec<Memory> = list(&case["lessons"]).iter().map(memory).collect();
        let topics = topics_of(&lessons, today);
        let stored = digest(text(&case["digest"]));
        let state = DigestState::from_value(&value(&case["state"]));
        let works = work(&topics, &stored, &state).expect("hashable");
        let proposed = validate(&value(&case["answer"]), &works).expect("a list");
        assert_eq!(proposal_rows(&proposed), case["proposed"], "proposed {i}");
        let found: Value = pairs(&works, &proposed)
            .iter()
            .map(|p| json!([p.id, p.lesson.handle, p.heading, p.line]))
            .collect();
        assert_eq!(found, case["pairs"], "pairs {i}");
        let checked = verdicts_of(&value(&case["checked"]));
        assert_eq!(
            checked.as_ref().map(verdict_rows).unwrap_or_default(),
            case["verdicts"],
            "verdicts {i}"
        );
        let verdicts = checked.unwrap_or_default();
        let ruled = decide(&works, &proposed, &verdicts, &stored, &state).expect("hashable");
        assert_eq!(ruled.digest.to_json(), text(&case["new"]), "digest {i}");
        assert_eq!(dumps(&ruled.state), text(&case["new_state"]), "state {i}");
        let c = ruled.counts;
        let counts = json!({
            "headings_written": c.headings_written,
            "lines_written": c.lines_written,
            "refused_code": c.refused_code,
            "refused_check": c.refused_check,
            "missing": c.missing,
            "unjudged": c.unjudged,
        });
        assert_eq!(counts, case["counts"], "counts {i}");
        let (cut, cut_state) = pruned(&ruled.digest, &ruled.state, &topics).expect("hashable");
        assert_eq!(cut.to_json(), text(&case["pruned"]), "pruned {i}");
        assert_eq!(dumps(&cut_state), text(&case["pruned_state"]), "state {i}");
    }
}

#[test]
fn odd_files_and_texts_are_read_as_python_reads_them() {
    for case in list(&cases()["digests"]) {
        let found = digest(text(&case["text"]));
        let folder = tempfile::tempdir().expect("a folder");
        let data = folder.path().join("data");
        write_digest(&data, &found).expect("written");
        let written = std::fs::read_to_string(data.join("rules-digest.json")).expect("the file");
        assert_eq!(written, text(&case["written"]), "{}", case["text"]);
        let names: Vec<_> = std::fs::read_dir(&data).expect("the folder").collect();
        assert_eq!(names.len(), 1, "no temporary file is left");
    }
    for case in list(&cases()["states"]) {
        let state = DigestState::from_value(&value(&case["file"]));
        assert_eq!(dumps(&state), text(&case["state"]), "{}", case["file"]);
    }
    for raw in list(&cases()["bad_answers"]) {
        assert!(validate(&value(raw), &[]).is_err(), "{raw}");
    }
    for row in list(&cases()["heading_problems"]) {
        assert_eq!(json!(heading_problem(text(&row[0]))), row[1], "{row}");
    }
    for case in list(&cases()["line_problems"]) {
        let m = memory(&case["lesson"]);
        for row in list(&case["found"]) {
            assert_eq!(
                json!(line_problem(text(&row[0]), &m)),
                row[1],
                "{}: {row}",
                m.claim
            );
        }
    }
}

/// Python's write would fail on such a text; here the form rules refuse it.
#[test]
fn a_text_with_a_lone_surrogate_is_refused() {
    let answer = parse_value_state(r#"{"topics": [{"topic": "a", "heading": "\ud800"}]}"#)
        .expect("held")
        .expect("JSON");
    let lessons = [];
    let works = [Work {
        topic: "a".to_owned(),
        lessons: lessons.to_vec(),
        heading: Heading::Write,
        write: Vec::new(),
        keep: HashMap::new(),
    }];
    let proposed = validate(&answer, &works).expect("a list");
    let heading = proposed["a"].heading.as_deref().expect("a text");
    assert!(heading_problem(heading).is_some());
}
