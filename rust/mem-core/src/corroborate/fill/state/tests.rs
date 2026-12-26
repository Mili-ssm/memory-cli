use super::{FillState, fill_fingerprint};

#[test]
fn the_state_is_read_defensively_and_written_as_python_writes_it() {
    let empty = r#"{"lessons": {}, "failures": {"count": 0, "fingerprint": null}}"#;
    for text in [
        None,
        Some("{"),
        Some("[]"),
        Some(r#"{"lessons": [], "failures": 3}"#),
    ] {
        assert_eq!(
            FillState::read(text).expect("read").dumps(),
            empty,
            "{text:?}"
        );
    }
    let held = r#"{"other": 1, "lessons": {"a": {"digest": "d", "count": 1, "x": "é"}, "b": 2}}"#;
    assert_eq!(
        FillState::read(Some(held)).expect("read").dumps(),
        r#"{"lessons": {"a": {"digest": "d", "count": 1, "x": "\u00e9"}}, "failures": {"count": 0, "fingerprint": null}}"#
    );
}

#[test]
fn attempts_and_failed_sessions_are_counted() {
    let mut state = FillState::read(None).expect("read");
    assert!(!state.charge("k", "d").expect("count"));
    assert!(state.charge("k", "d").expect("count"));
    assert!(!state.charge("k", "other claim").expect("count"));
    for _ in 0..3 {
        assert!(!state.waits("f"));
        state.failed("f");
    }
    assert!(state.waits("f"));
    assert!(!state.waits("g"));
    let huge = r#"{"lessons": {"k": {"digest": "d", "count": 100000000000000000000000000000000}}}"#;
    // a count no run can have written counts as given up
    let charged = FillState::read(Some(huge)).expect("read").charge("k", "d");
    assert_eq!(charged, Ok(true));
}

#[test]
fn the_fingerprint_does_not_depend_on_the_order() {
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    // sha256 of `[["a", "1"], ["b", "2"]]`
    let found = fill_fingerprint(vec![pair("b", "2"), pair("a", "1")]);
    assert_eq!(
        found,
        fill_fingerprint(vec![pair("a", "1"), pair("b", "2")])
    );
}
