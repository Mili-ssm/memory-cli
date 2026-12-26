use super::{columns, parse};
use crate::cli::argv;
use mem_core::config::Env;
use mem_core::memories::Which;

#[test]
fn the_exact_spellings_are_native() {
    let all = parse(&argv(&[
        "--all", "--dead", "--names", "--kind", "state", "--limit", "5", "--offset", "2",
    ]))
    .expect("native");
    assert_eq!(all.which, Which::All);
    assert!(all.dead && all.shape.names && !all.shape.full);
    assert_eq!(
        (all.kind.as_deref(), all.limit, all.offset),
        (Some("state"), Some(5), 2)
    );
    let named = parse(&argv(&["--project", "demo", "--pretty"])).expect("native");
    assert_eq!(named.which, Which::Named("demo".to_owned()));
    assert_eq!(parse(&argv(&[])).expect("native").which, Which::Project);
}

#[test]
fn everything_else_goes_to_python() {
    for other in [
        vec!["--quarantine", "--quarantine"],
        vec!["--pretty", "--full", "--full"],
        vec!["--global", "--all"],
        vec!["--project", "a", "--global"],
        vec!["--project"],
        vec!["--project", "-x"],
        vec!["--kind", "nonsense"],
        vec!["--limit", "-1"],
        vec!["--limit", "1_0"],
        vec!["--limit=5"],
        vec!["--dead", "--dead"],
        vec!["--offset", "1", "--offset", "2"],
        vec!["--nam"],
        vec!["extra"],
        vec!["--help"],
    ] {
        assert!(parse(&argv(&other)).is_none(), "{other:?}");
    }
}

#[test]
fn quarantine_and_pretty_with_full_are_native() {
    let both = parse(&argv(&["--quarantine", "--global", "--pretty", "--full"])).expect("native");
    assert!(both.quarantine && both.shape.pretty && both.shape.full);
    assert_eq!(both.which, Which::Global);
    assert!(!parse(&argv(&[])).expect("native").quarantine);
}

#[test]
fn the_width_is_a_positive_columns_else_the_terminal_else_100() {
    let with = |value: &str| Env::from_pairs([("COLUMNS", value)]);
    assert_eq!(columns(&with("60"), || Some(80)), 60);
    assert_eq!(columns(&with(" 6_0 "), || None), 60);
    for unusable in ["0", "", "-5", "abc"] {
        assert_eq!(columns(&with(unusable), || Some(80)), 80, "{unusable}");
        assert_eq!(columns(&with(unusable), || None), 100, "{unusable}");
    }
    assert_eq!(columns(&Env::from_pairs([]), || Some(80)), 80);
}
