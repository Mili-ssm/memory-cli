use super::parse;
use mem_core::memories::More;
use std::ffi::OsString;

fn words(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

#[test]
fn more_takes_a_topic_only_when_a_word_without_a_dash_follows() {
    assert_eq!(parse(&words(&[])), Some((More::No, None)));
    assert_eq!(parse(&words(&["--more"])), Some((More::All, None)));
    assert_eq!(
        parse(&words(&["--more", "git"])),
        Some((More::Topic("git"), None))
    );
    assert_eq!(
        parse(&words(&["--more", "--layout", "grouped"])),
        Some((More::All, Some("grouped")))
    );
}

#[test]
fn everything_else_goes_to_python() {
    for other in [
        vec!["--read", "a"],
        vec!["--unread"],
        vec!["--layout", "wide"],
        vec!["--layout"],
        vec!["--more", ""],
        vec!["--more", "-x"],
        vec!["--more=x"],
        vec!["--more", "--more"],
        vec!["--more", "a", "b"],
        vec!["--lay", "flat"],
    ] {
        assert!(parse(&words(&other)).is_none(), "{other:?}");
    }
}
