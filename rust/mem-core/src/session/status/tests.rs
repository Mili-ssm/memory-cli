use super::{capture_line, day_of, failure, int_of, reason_of};
use serde_json::{Value, json};

fn status(value: &Value) -> serde_json::Map<String, Value> {
    value.as_object().expect("object").clone()
}

#[test]
fn a_running_status_fails_only_after_an_hour() {
    let running = status(&json!({"state": "running", "started": 1000}));
    assert!(failure(&running, 4600.0).is_none());
    assert!(failure(&running, 4601.0).is_some());
    // a boolean is a number to Python
    let odd = status(&json!({"state": "running", "started": true}));
    assert!(failure(&odd, 4000.0).is_some());
}

#[test]
fn a_failure_needs_a_truthy_reason() {
    assert!(failure(&status(&json!({"failure": {"reason": ""}})), 0.0).is_none());
    assert!(failure(&status(&json!({"failure": {"reason": 0}})), 0.0).is_none());
    assert!(failure(&status(&json!({"failure": {"reason": "x"}})), 0.0).is_some());
}

#[test]
fn a_timestamp_that_python_cannot_read_is_told_apart_from_one_this_port_will_not() {
    assert!(day_of(&json!([1]), 5.0).expect("answer").is_none());
    assert!(day_of(&json!("5"), 5.0).is_err());
    assert!(day_of(&json!(-5), 5.0).is_err());
    assert!(
        day_of(&json!(0), 86_400.0 * 400.0)
            .expect("answer")
            .is_some(),
        "falsy means now"
    );
}

#[test]
fn reasons_are_one_line_and_capped() {
    let long = "a ".repeat(300);
    assert_eq!(reason_of(&json!(" x \n y ")).expect("text"), "x y");
    assert_eq!(reason_of(&json!(long)).expect("text").chars().count(), 200);
    assert!(reason_of(&json!(1.5)).is_err());
}

#[test]
fn only_integers_count_as_ints() {
    assert_eq!(int_of(Some(&json!(true))).expect("int"), Some(1));
    assert_eq!(int_of(Some(&json!(2.0))).expect("int"), None);
    assert!(int_of(Some(&json!(u64::MAX))).is_err());
}

#[test]
fn a_capture_status_that_cannot_be_read_is_said() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("capture/status.json");
    assert_eq!(capture_line(Some(temp.path()), 0.0).unwrap(), None);
    std::fs::create_dir_all(&path).unwrap();
    let line = capture_line(Some(temp.path()), 0.0)
        .unwrap()
        .expect("a line");
    assert!(line.contains("status.json cannot be read"), "{line}");
}
