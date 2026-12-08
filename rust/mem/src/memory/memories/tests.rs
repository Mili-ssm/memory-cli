use super::parse;
use mem_core::memories::Which;
use std::ffi::OsString;

fn words(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

#[test]
fn the_exact_spellings_are_native() {
    let all = parse(&words(&[
        "--all", "--dead", "--names", "--kind", "state", "--limit", "5", "--offset", "2",
    ]))
    .expect("native");
    assert_eq!(all.which, Which::All);
    assert!(all.dead && all.shape.names && !all.shape.full);
    assert_eq!(
        (all.kind.as_deref(), all.limit, all.offset),
        (Some("state"), Some(5), 2)
    );
    let named = parse(&words(&["--project", "demo", "--pretty"])).expect("native");
    assert_eq!(named.which, Which::Named("demo".to_owned()));
    assert_eq!(parse(&words(&[])).expect("native").which, Which::Project);
}

#[test]
fn everything_else_goes_to_python() {
    for other in [
        vec!["--quarantine"],
        vec!["--pretty", "--full"],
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
        assert!(parse(&words(&other)).is_none(), "{other:?}");
    }
}
