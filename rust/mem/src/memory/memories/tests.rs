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
fn the_width_is_columns_else_100_unless_a_terminal_must_be_measured() {
    let with = |value: &str| Env::from_pairs([("COLUMNS", value)]);
    let none = Env::from_pairs([]);
    assert_eq!(columns(&none, false), Some(100));
    assert_eq!(columns(&none, true), None);
    assert_eq!(columns(&with("60"), true), Some(60));
    assert_eq!(columns(&with(" 60 "), false), Some(60));
    assert_eq!(columns(&with("0"), false), Some(100));
    assert_eq!(columns(&with("0"), true), None);
    assert_eq!(columns(&with(""), false), Some(100));
    for odd in ["-5", "6_0", "abc", "1234567890"] {
        assert_eq!(columns(&with(odd), false), None, "{odd}");
    }
}
