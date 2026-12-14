use super::{listing, read_log};
use crate::memories::Outcome;
use crate::py::json::value::{PyValue, parse_value};
use serde_json::{Value, json};

fn object(value: &Value) -> PyValue {
    object_of(&value.to_string())
}

fn object_of(text: &str) -> PyValue {
    parse_value(text).expect("held").expect("read")
}

fn entries(values: &[Value]) -> Vec<PyValue> {
    values.iter().map(object).collect()
}

fn settling(seq: i64, claims: &Value) -> Value {
    json!({"seq": seq, "date": "2026-12-01", "decision": "merge", "claims": claims})
}

#[test]
fn acknowledged_and_undone_settlings_are_left_out_unless_all_is_asked() {
    let claims = json!({"older": "a", "newer": "b"});
    let log = entries(&[
        settling(1, &claims),
        settling(2, &claims),
        settling(3, &claims),
        json!({"undo": 3, "date": "2026-12-02"}),
    ]);
    let state = object(&json!({"judged": [], "acked": 1}));
    assert_eq!(
        listing(&state, &log, false).expect("lines"),
        ["2\t2026-12-01\tmerge\ta | b"]
    );
    assert_eq!(
        listing(&state, &log, true).expect("lines"),
        [
            "1\t2026-12-01\tmerge\ta | b",
            "2\t2026-12-01\tmerge\ta | b",
            "3\t2026-12-01\tmerge\ta | b  (undone 2026-12-02)"
        ]
    );
}

#[test]
fn a_missing_claim_prints_as_empty_and_a_value_of_another_type_is_pythons() {
    let state = object(&json!({"judged": []}));
    let bare = entries(&[json!({"seq": 1, "date": "d", "decision": "merge"})]);
    assert_eq!(
        listing(&state, &bare, true).expect("lines"),
        ["1\td\tmerge\t | "]
    );
    for odd in [
        json!({"seq": 1, "date": "d", "decision": "merge", "claims": null}),
        json!({"seq": 1, "date": "d"}),
    ] {
        assert!(listing(&state, &entries(&[odd]), true).is_err());
    }
    // a float prints as Python prints it
    let float =
        entries(&[json!({"seq": 1, "date": 1.5, "decision": "merge", "claims": {"older": 1e2}})]);
    assert_eq!(
        listing(&state, &float, true).expect("lines"),
        ["1\t1.5\tmerge\t100.0 | "]
    );
    // a float seq is no settling, as in Python
    let skipped = entries(&[json!({"seq": 1.0, "date": "d", "decision": "merge"})]);
    assert_eq!(listing(&state, &skipped, true).expect("lines").len(), 0);
}

/// What Python's `json` reads and `str` prints that `serde_json` cannot hold.
#[test]
fn values_only_python_holds_print_as_python_prints_them() {
    let state = object(&json!({"judged": []}));
    let log = [
        r#"{"seq": true, "date": NaN, "decision": Infinity, "claims": {"older": -Infinity, "newer": 18446744073709551616}}"#,
        r#"{"seq": 1e999, "date": 1}"#,
        r#"{"seq": 2, "date": [1e16, "it's", null, false], "decision": {"a": 1e-5}}"#,
    ]
    .map(object_of);
    assert_eq!(
        listing(&state, &log, true).expect("lines"),
        [
            "True\tnan\tinf\t-inf | 18446744073709551616",
            "2\t[1e+16, \"it's\", None, False]\t{'a': 1e-05}\t | "
        ]
    );
}

#[test]
fn the_acknowledged_number_is_compared_exactly() {
    let log = entries(&[settling(1, &json!({})), settling(2, &json!({}))]);
    for (acked, shown) in [
        ("1.5", 1),
        ("NaN", 2),
        ("Infinity", 0),
        ("-Infinity", 2),
        ("true", 1),
        ("2.0", 0),
        ("170141183460469231731687303715884105727", 0),
    ] {
        let state = object_of(&format!("{{\"judged\": [], \"acked\": {acked}}}"));
        assert_eq!(
            listing(&state, &log, false).expect("lines").len(),
            shown,
            "{acked}"
        );
    }
}

#[test]
fn an_acked_that_is_no_integer_is_pythons() {
    let state = object(&json!({"judged": [], "acked": "1"}));
    assert!(listing(&state, &[], false).is_err());
    // listing everything never compares with it
    assert!(listing(&state, &[], true).is_ok());
}

#[test]
fn bad_lines_are_skipped_and_the_ones_only_python_reads_are_not() {
    let dir = tempfile::tempdir().expect("dir");
    let log = dir.path().join(".settle-log");
    std::fs::write(&log, "{\"seq\": 1}\nnot json\n[1]\n\n7\n{\"seq\": 2}").expect("write");
    assert_eq!(read_log(dir.path()).expect("log").len(), 2);
    std::fs::write(&log, "{\"seq\": NaN}\n").expect("write");
    assert_eq!(read_log(dir.path()).expect("log").len(), 1);
    std::fs::write(&log, "{\"seq\": \"\\ud800\"}\n").expect("write");
    assert!(read_log(dir.path()).is_err());
    std::fs::write(&log, b"\xff\n").expect("write");
    // not UTF-8: Python's `UnicodeDecodeError`, answered with its words
    assert!(matches!(
        read_log(dir.path()),
        Err(Outcome::Done { code: 2, .. })
    ));
    std::fs::remove_file(&log).expect("remove");
    assert_eq!(read_log(dir.path()).expect("log").len(), 0);
}
