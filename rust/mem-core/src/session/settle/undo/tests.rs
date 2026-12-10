use super::{Ordered, Planned, plain, plan, sha256_hex};
use crate::memories::Outcome;
use std::fmt::Write as _;
use std::path::Path;

const BEFORE: &str = "---\nclaim: old\n---\n";
const AFTER: &str = "---\nclaim: new\n---\n";

/// A folder where settling 1 (a merge) changed the records `handles`, each logged and left as the settling wrote.
fn settled(folder: &Path, handles: &[&str]) {
    let mut files = Vec::new();
    let mut curation = String::new();
    for handle in handles {
        std::fs::write(folder.join(format!("{handle}.md")), AFTER).unwrap();
        files.push(format!(
            "\"{handle}\": {{\"before\": \"{}\", \"after\": \"{}\"}}",
            sha256_hex(BEFORE.as_bytes()),
            sha256_hex(AFTER.as_bytes())
        ));
        let _ = writeln!(
            curation,
            "{{\"t\": \"2026-12-06T08:00:00Z\", \"action\": \"merge\", \"handle\": \"{handle}\", \"before\": \"---\\nclaim: old\\n---\\n\"}}"
        );
    }
    std::fs::write(folder.join(".curation-log"), curation).unwrap();
    let line = format!(
        "{{\"seq\": 1, \"date\": \"2026-12-06\", \"decision\": \"merge\", \"files\": {{{}}}}}\n",
        files.join(", ")
    );
    std::fs::write(folder.join(".settle-log"), line).unwrap();
}

fn refusal(planned: Result<Planned, Outcome>) -> (i32, String) {
    match planned {
        Ok(Planned::Refused(Outcome::Done { stderr, code, .. })) => (code, stderr),
        _ => panic!("not a refusal"),
    }
}

#[test]
fn the_records_come_in_the_order_the_log_names_them() {
    let folder = tempfile::tempdir().unwrap();
    settled(folder.path(), &["zeta", "alpha"]);
    let Ok(Planned::Undo(items)) = plan(folder.path(), 1) else {
        panic!("not an undo");
    };
    let handles: Vec<&str> = items.iter().map(|item| item.handle.as_str()).collect();
    assert_eq!(handles, ["zeta", "alpha"]);
}

#[test]
fn a_repeated_key_keeps_its_first_place_and_the_last_value() {
    let Ordered(found) = serde_json::from_str(r#"{"b": 1, "a": 2, "b": 3}"#).unwrap();
    assert_eq!(
        found,
        [("b".to_owned(), 3.into()), ("a".to_owned(), 2.into())]
    );
}

#[test]
fn a_record_edited_since_is_refused_and_nothing_is_touched() {
    let folder = tempfile::tempdir().unwrap();
    settled(folder.path(), &["a", "b"]);
    std::fs::write(folder.path().join("b.md"), "edited").unwrap();
    let (code, err) = refusal(plan(folder.path(), 1));
    assert_eq!(code, 2);
    assert!(err.starts_with("mem: m:b was changed again since settling 1"));
    assert_eq!(
        std::fs::read_to_string(folder.path().join("a.md")).unwrap(),
        AFTER
    );
}

#[test]
fn only_the_last_record_changed_still_stops_every_restore() {
    let folder = tempfile::tempdir().unwrap();
    settled(folder.path(), &["a", "b", "c"]);
    std::fs::remove_file(folder.path().join("c.md")).unwrap();
    let (code, err) = refusal(plan(folder.path(), 1));
    assert_eq!(code, 2);
    assert!(err.starts_with("mem: m:c was changed again since settling 1"));
    for kept in ["a", "b"] {
        let text = std::fs::read_to_string(folder.path().join(format!("{kept}.md"))).unwrap();
        assert_eq!(text, AFTER);
    }
}

#[test]
fn an_unknown_or_undone_settling_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    settled(folder.path(), &["a"]);
    assert_eq!(refusal(plan(folder.path(), 5)).1, "mem: no settling 5\n");
    let log = folder.path().join(".settle-log");
    let text = std::fs::read_to_string(&log).unwrap() + "{\"undo\": 1, \"date\": \"2026-12-07\"}\n";
    std::fs::write(log, text).unwrap();
    assert_eq!(
        refusal(plan(folder.path(), 1)).1,
        "mem: settling 1 was already undone on 2026-12-07\n"
    );
}

#[test]
fn a_decision_other_than_the_three_is_left_to_python() {
    let folder = tempfile::tempdir().unwrap();
    settled(folder.path(), &["a"]);
    let log = folder.path().join(".settle-log");
    let text = std::fs::read_to_string(&log)
        .unwrap()
        .replace("merge", "hold");
    std::fs::write(log, text).unwrap();
    assert!(matches!(plan(folder.path(), 1), Err(Outcome::Defer(_))));
}

#[test]
fn only_a_name_in_the_folder_itself_is_a_handle() {
    assert!(plain("a-b.c"));
    assert!(!plain("") && !plain("../a") && !plain("a/b") && !plain("a\\b") && !plain("c:a"));
}
