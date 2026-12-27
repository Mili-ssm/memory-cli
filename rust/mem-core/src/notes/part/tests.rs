#![cfg(unix)]

use super::{CURATION_LOG, after_failed_note, write};
use crate::memories::{Outcome, done};
use crate::platform::store_write::Written;

#[test]
fn a_failed_rollback_is_a_failure_naming_what_is_left() {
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
        done(String::new(), "mem: a store that fails\n".to_owned(), 2),
    );
    let Outcome::Done { stderr, code, .. } = answer;
    assert_eq!(code, 1);
    assert!(stderr.contains("a store that fails"), "{stderr}");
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
    let answer = after_failed_note(
        &written,
        done(String::new(), "mem: a store\n".to_owned(), 2),
    );
    let Outcome::Done { stderr, code, .. } = answer;
    assert_eq!((stderr.as_str(), code), ("mem: a store\n", 2));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "another process\n");
}
