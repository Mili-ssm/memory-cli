use super::parse;
use crate::cli::argv;
use mem_core::memories::More;

#[test]
fn more_takes_a_topic_only_when_a_word_without_a_dash_follows() {
    assert_eq!(parse(&argv(&[])), Some((More::No, None)));
    assert_eq!(parse(&argv(&["--more"])), Some((More::All, None)));
    assert_eq!(
        parse(&argv(&["--more", "git"])),
        Some((More::Topic("git"), None))
    );
    assert_eq!(
        parse(&argv(&["--more", "--layout", "grouped"])),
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
        assert!(parse(&argv(&other)).is_none(), "{other:?}");
    }
}
