use super::{listing, read_log};
use crate::memories::Outcome;
use serde_json::{Map, Value, json};

fn object(value: &Value) -> Map<String, Value> {
    value.as_object().expect("object").clone()
}

fn entries(values: &[Value]) -> Vec<Map<String, Value>> {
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
        json!({"seq": true, "date": "d", "decision": "merge"}),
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
