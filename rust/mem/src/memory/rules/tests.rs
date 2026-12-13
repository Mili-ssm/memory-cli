use super::{Options, parse};
use crate::cli::argv;
use mem_core::memories::More;

fn only<'a>(more: More<'a>, layout: Option<&'a str>) -> Options<'a> {
    Options {
        more,
        layout,
        unread: false,
        read: None,
    }
}

#[test]
fn more_takes_a_topic_only_when_a_word_without_a_dash_follows() {
    assert_eq!(parse(&argv(&[])), Some(only(More::No, None)));
    assert_eq!(parse(&argv(&["--more"])), Some(only(More::All, None)));
    assert_eq!(
        parse(&argv(&["--more", "git"])),
        Some(only(More::Topic("git"), None))
    );
    assert_eq!(
        parse(&argv(&["--more", "--layout", "grouped"])),
        Some(only(More::All, Some("grouped")))
    );
    assert_eq!(
        parse(&argv(&["--more", "-5"])),
        Some(only(More::Topic("-5"), None))
    );
    assert_eq!(
        parse(&argv(&["--more", ""])),
        Some(only(More::Topic(""), None))
    );
}

#[test]
fn a_repeated_option_keeps_its_last_value() {
    assert_eq!(
        parse(&argv(&["--more", "a", "--more"])),
        Some(only(More::All, None))
    );
    assert_eq!(
        parse(&argv(&["--layout", "flat", "--layout", "digest"])),
        Some(only(More::No, Some("digest")))
    );
    let words = argv(&["--read", "a", "--read", "b", "c"]);
    let read = parse(&words).unwrap();
    assert_eq!(read.read, Some(vec!["b", "c"]));
}

#[test]
fn unread_and_read_are_read_with_the_other_options() {
    assert!(parse(&argv(&["--unread"])).unwrap().unread);
    let words = argv(&["--read", "m:a", "b", "--unread"]);
    let both = parse(&words).unwrap();
    assert!(both.unread);
    assert_eq!(both.read, Some(vec!["m:a", "b"]));
}

#[test]
fn everything_else_goes_to_python() {
    for other in [
        vec!["--read"],
        vec!["--read", "-x"],
        vec!["--layout", "wide"],
        vec!["--layout", "flat", "--layout", "wide"],
        vec!["--layout"],
        vec!["--more", "-x"],
        vec!["--more", "-1e3"],
        vec!["--read", "a", "-1e3"],
        vec!["--more", "a", "b"],
        vec!["--lay", "flat"],
        vec!["--more=x"],
    ] {
        assert!(parse(&argv(&other)).is_none(), "{other:?}");
    }
}
