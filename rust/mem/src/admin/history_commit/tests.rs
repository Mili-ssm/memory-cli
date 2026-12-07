use super::{finish, parse};
use mem_core::config::Env;
use mem_core::store_history::commit::{IN_PROGRESS_TEXT, Report};
use std::ffi::OsString;

fn words(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

#[test]
fn only_commit_with_an_optional_message_is_native() {
    assert_eq!(parse(&words(&["commit"])), Some(""));
    assert_eq!(parse(&words(&["commit", "-m", "text"])), Some("text"));
    assert_eq!(parse(&words(&["commit", "-m", ""])), Some(""));
    for other in [
        words(&[]),
        words(&["log"]),
        words(&["commit", "--hook"]),
        words(&["commit", "-m"]),
        words(&["commit", "-m", "-x"]),
        words(&["commit", "-mtext"]),
        words(&["commit", "--message", "x"]),
        words(&["commit", "-m", "x", "--point", "end"]),
        words(&["-n", "3", "commit"]),
        words(&["commit", "extra"]),
    ] {
        assert_eq!(parse(&other), None, "{other:?}");
    }
}

fn outcome(report: &Report) -> (String, String, i32) {
    let env = Env::from_pairs([("MEM_USAGE_LOG", "0")]);
    finish(std::path::Path::new("/nonexistent"), &env, report)
}

#[test]
fn a_clean_commit_prints_its_id_and_the_held_files() {
    let report = Report {
        commit: Some("abc1234".to_owned()),
        held: vec!["b.md".to_owned()],
        ..Report::default()
    };
    assert_eq!(
        outcome(&report),
        ("abc1234\n".to_owned(), "held back: b.md\n".to_owned(), 0)
    );
}

#[test]
fn nothing_to_commit_is_said_and_a_failure_hides_the_held_files() {
    assert_eq!(
        outcome(&Report::default()),
        ("nothing to commit\n".to_owned(), String::new(), 0)
    );
    let failed = Report {
        held: vec!["b.md".to_owned()],
        warnings: vec!["held-back list: x".to_owned()],
        error: Some(IN_PROGRESS_TEXT.to_owned()),
        ..Report::default()
    };
    assert_eq!(
        outcome(&failed),
        (
            "nothing to commit\n".to_owned(),
            format!("mem: history: held-back list: x\nmem: history: {IN_PROGRESS_TEXT}\n"),
            1
        )
    );
}
