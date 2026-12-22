use super::{
    Session, after_failure, codex_root, cwd_value, owner_thread, rollout_meta, seconds,
    session_budget, sweep_limit_reached, sweepable, window_failure, without_paths,
};
use std::path::Path;

#[test]
fn a_setting_that_is_no_usable_number_reads_as_the_default() {
    for bad in [None, Some("x"), Some("-1"), Some("nan"), Some("inf")] {
        assert!((seconds(bad, 5.0) - 5.0).abs() < f64::EPSILON, "{bad:?}");
    }
    assert!(seconds(Some("0"), 5.0).abs() < f64::EPSILON);
    assert!((session_budget(Some("0")) - 0.25).abs() < f64::EPSILON);
    assert!((session_budget(Some(" 1.5 ")) - 1.5).abs() < f64::EPSILON);
}

#[test]
fn a_window_fails_by_its_exit_or_when_mem_recorded_nothing() {
    assert_eq!(window_failure(1, Some("x"), 0, &[]).as_deref(), Some("x"));
    assert_eq!(
        window_failure(2, None, 0, &[]).as_deref(),
        Some("exit code 2")
    );
    let failed = [Some("mem failed: boom"), Some("mem could not run")];
    assert_eq!(
        window_failure(0, None, 2, &failed).as_deref(),
        Some("mem failed: boom")
    );
    assert_eq!(window_failure(0, None, 2, &[failed[0], None]), None);
    assert_eq!(window_failure(0, None, 0, &[]), None);
    assert_eq!(
        without_paths("cannot read /h/x now"),
        "cannot read (path) now"
    );
}

#[test]
fn a_window_is_retried_once_then_given_up() {
    let start = Session {
        offset: 4,
        attempts: 0,
    };
    let (again, gave_up) = after_failure(start, 9);
    assert_eq!((again.offset, again.attempts, gave_up), (4, 1, false));
    let (next, gave_up) = after_failure(again, 9);
    assert_eq!((next.offset, next.attempts, gave_up), (9, 0, true));
}

#[test]
fn a_sweep_takes_idle_files_within_its_limits() {
    assert!(!sweepable(3600.0) && sweepable(7.0 * 3600.0) && !sweepable(8.0 * 86_400.0));
    assert!(!sweep_limit_reached(1, 9, 3));
    for limit in [(2, 0, 0), (0, 10, 0), (0, 0, 4)] {
        assert!(sweep_limit_reached(limit.0, limit.1, limit.2), "{limit:?}");
    }
}

#[test]
fn a_codex_rollout_is_told_by_its_day_folders_and_first_line() {
    let root = codex_root(Path::new("/c/sessions/2026/12/22/r.jsonl"));
    assert_eq!(root.as_deref(), Some(Path::new("/c/sessions")));
    assert_eq!(codex_root(Path::new("/c/projects/x/r.jsonl")), None);
    let meta = rollout_meta(r#"{"type":"session_meta","payload":{"cwd":"/w"}}"#);
    assert!(meta.as_ref().is_some_and(owner_thread));
    let other = rollout_meta(r#"{"type":"session_meta","payload":{"thread_source":null}}"#);
    assert!(!other.as_ref().is_none_or(owner_thread));
    assert_eq!(cwd_value(br#"{"cwd":"/w"}"#).as_deref(), Some("/w"));
    assert_eq!(
        cwd_value(br#"{"payload":{"cwd":"/p"}}"#).as_deref(),
        Some("/p")
    );
    assert_eq!(cwd_value(br#"{"cwd":3}"#), None);
}
