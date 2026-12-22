use super::super::shared::{budget_of, sheet_of};
use super::pass::Outcome;
use mem_core::config::Env;
use mem_core::memories::rules::Counts;
use std::ffi::OsString;

#[test]
fn a_budget_that_is_no_positive_number_is_the_default() {
    for (given, want) in [
        (None, 0.25),
        (Some("x"), 0.25),
        (Some("0"), 0.25),
        (Some("-1"), 0.25),
        (Some("inf"), 0.25),
        (Some("nan"), 0.25),
        (Some(" 0.6 "), 0.6),
    ] {
        assert!((budget_of(given) - want).abs() < 1e-9, "{given:?}");
    }
}

#[test]
fn a_sheet_inside_a_repository_is_refused() {
    let dir = tempfile::tempdir().expect("a temp folder");
    std::fs::create_dir_all(dir.path().join("repo/.git")).expect("repo");
    let env = Env::from_pairs([("HOME", "/nowhere")]);
    let ask = |path: std::path::PathBuf| sheet_of(Some(&path.into_os_string()), &env);
    assert!(ask(dir.path().join("repo/sub/s.md")).is_err());
    assert_eq!(
        ask(dir.path().join("s.md")),
        Ok(Some(dir.path().join("s.md")))
    );
    assert_eq!(sheet_of(None, &env), Ok(None));
    assert_eq!(sheet_of(Some(&OsString::new()), &env), Ok(None));
}

#[test]
fn the_result_is_the_line_python_prints() {
    let result = Outcome {
        topics: 1,
        counts: Counts {
            headings_written: 1,
            lines_written: 3,
            ..Counts::default()
        },
        cost: 0.03 + 0.03,
        stopped: None,
    };
    assert_eq!(
        result.to_json(),
        r#"{"topics": 1, "headings_written": 1, "lines_written": 3, "refused_code": 0, "refused_check": 0, "missing": 0, "unjudged": 0, "cost": 0.06, "stopped": null}"#
    );
}
