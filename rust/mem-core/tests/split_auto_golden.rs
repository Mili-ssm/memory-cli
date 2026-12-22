//! The pure decisions of the automatic split against what Python 3.12 gave (`tests/golden/split_auto/cases.json`,
//! made by `generate.py` beside it).

use mem_core::py::json::value::{PyValue, parse_value};
use mem_core::split_auto::{
    CHECKER_KEYS, DECLINED_FILE, EDITOR_KEYS, INTENT_FILE, Receipt, candidate_lines, claim_of,
    decline_key, digest_of, is_declined, json_object, read_declined, read_intent, receipt_state,
    status_pending, undo_command,
};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

fn cases(name: &str) -> Vec<Value> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/golden/split_auto/cases.json"
    );
    let all: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("the golden file")).expect("JSON");
    all[name].as_array().expect("a list").clone()
}

/// Each case of `name` as (input, what Python gave).
fn pairs(name: &str) -> Vec<(Value, Value)> {
    cases(name)
        .into_iter()
        .map(|case| (case[0].clone(), case[1].clone()))
        .collect()
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}

fn python(source: &str) -> PyValue {
    parse_value(source).expect("readable").expect("JSON")
}

/// A folder holding `name` with the text of the case, or nothing for `null`.
fn folder_with(name: &str, content: &Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temp folder");
    if let Some(content) = content.as_str() {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).expect("folders");
        fs::write(path, content).expect("a file");
    }
    dir
}

#[test]
fn digests_undo_answers_and_candidates_are_pythons() {
    for (input, want) in pairs("digest") {
        assert_eq!(digest_of(&python(text(&input))), text(&want), "{input}");
    }
    let undo = cases("undo");
    assert_eq!(undo_command(text(&undo[0])), text(&undo[1]));
    for (name, keys) in [("editor", &EDITOR_KEYS[..]), ("checker", &CHECKER_KEYS[..])] {
        for (input, want) in pairs(name) {
            let got = json_object(text(&input), keys).map(|found| {
                Value::Object(found.into_iter().map(|(k, v)| (k, json!(v))).collect())
            });
            assert_eq!(got.unwrap_or(Value::Null), want, "{name}: {input}");
        }
    }
    for (input, want) in pairs("candidates") {
        assert_eq!(json!(candidate_lines(text(&input))), want, "{input}");
    }
}

#[test]
fn the_state_files_are_read_as_python_reads_them() {
    for (input, want) in pairs("intent") {
        let dir = folder_with(INTENT_FILE, &input);
        let got = match read_intent(dir.path()) {
            Ok(None) => json!("missing"),
            Ok(Some(i)) => json!([i.group, i.part, i.topic, i.digest]),
            Err(_) => json!("malformed"),
        };
        assert_eq!(got, want, "intent {input}");
    }
    let group = text(&cases("undo")[0]).to_owned();
    for (input, want) in pairs("receipt") {
        let dir = folder_with(&format!(".split-history/{group}.json"), &input);
        let got = match receipt_state(dir.path(), &group) {
            Ok(None) => "none",
            Ok(Some(Receipt::Applied)) => "applied",
            Ok(Some(Receipt::Undone)) => "undone",
            Err(_) => "error",
        };
        assert_eq!(got, text(&want), "receipt {input}");
    }
    for (input, want) in pairs("declined") {
        let dir = folder_with(DECLINED_FILE, &input);
        let got = read_declined(dir.path()).expect("readable");
        assert_eq!(
            PyValue::List(got),
            python(&want.to_string()),
            "declined {input}"
        );
    }
    for (input, want) in pairs("pending") {
        let got = status_pending(text(&input)).map_or_else(|_| json!("error"), |p| json!(p));
        assert_eq!(got, want, "status {input}");
    }
}

#[test]
fn claims_and_decline_keys_are_pythons() {
    for (line, want) in pairs("claim") {
        let note = json!(format!("---\n{}\n---\n\nNote.\n", text(&line)));
        let dir = folder_with("n.md", &note);
        let got = claim_of(&dir.path().join("n.md")).expect("a claim");
        assert_eq!(got, text(&want), "claim {line}");
    }
    let keys: Vec<PyValue> = pairs("key")
        .into_iter()
        .filter_map(|(input, want)| {
            let got = decline_key(&python(text(&input)));
            if want == json!("error") {
                assert!(got.is_err(), "{input}");
                return None;
            }
            let got = got.expect("a key");
            assert_eq!(
                digest_of(&got),
                digest_of(&python(&want.to_string())),
                "{input}"
            );
            Some(got)
        })
        .collect();
    assert!(
        is_declined(&keys[..1], &keys[1]),
        "the order of keys does not matter"
    );
    assert!(!is_declined(&keys[..1], &PyValue::Dict(Vec::new())));
}
