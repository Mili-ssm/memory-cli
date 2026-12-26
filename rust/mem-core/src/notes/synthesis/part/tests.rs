#![cfg(unix)]

use super::{CURATION_LOG, after_failed_note, write};
use crate::memories::Outcome;
use crate::platform::store_write::Written;

#[test]
fn a_failed_rollback_is_a_failure_naming_what_is_left_and_never_a_hand_over() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queues.md");
    let log = dir.path().join(CURATION_LOG);
    std::fs::write(&path, "before").unwrap();
    let mut written = Written::default();
    write(
        &mut written,
        &path,
        ("queues", "append"),
        ("before", "after"),
        "now",
    )
    .unwrap();
    // The add wrote both files; the log cannot go back (a folder is there), the synthesis can.
    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir_all(log.join("inside")).unwrap();
    let answer = after_failed_note(
        &written,
        Outcome::unported("a store whose check Python words itself"),
    );
    let Outcome::Done { stderr, code, .. } = answer else {
        panic!("a hand-over would add the section twice");
    };
    assert_eq!(code, 1);
    assert!(
        stderr.contains("a store whose check Python words itself"),
        "{stderr}"
    );
    assert!(stderr.contains(CURATION_LOG), "{stderr}");
    assert!(!stderr.contains("queues.md"), "{stderr}");
    // both files were attempted: the synthesis is back although the log failed
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");
}

#[test]
fn a_rollback_that_worked_keeps_the_answer_that_ended_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queues.md");
    std::fs::write(&path, "before").unwrap();
    let mut written = Written::default();
    write(
        &mut written,
        &path,
        ("queues", "append"),
        ("before", "after"),
        "now",
    )
    .unwrap();
    let log = dir.path().join(CURATION_LOG);
    let ours = std::fs::read_to_string(&log).unwrap();
    std::fs::write(&log, format!("{ours}another process\n")).unwrap();
    let answer = after_failed_note(&written, Outcome::unported("a store"));
    let Outcome::Done { stderr, code, .. } = answer else {
        panic!("answered");
    };
    assert_eq!(
        (stderr.as_str(), code),
        ("mem: a store; nothing was written\n", 1)
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "another process\n");
}
