use super::{Options, Where, command, run};
use std::ffi::OsString;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

fn options(words: &[&str]) -> Option<Options> {
    let matches = command()
        .try_get_matches_from(std::iter::once("mem search").chain(words.iter().copied()))
        .expect("parses");
    Options::from_matches(&matches)
}

#[test]
fn only_search_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "search", "x"], &[]] {
        assert_eq!(run(&os(other)), None, "{other:?}");
    }
}

#[test]
fn what_argparse_words_goes_to_python_before_any_store_is_read() {
    for rest in [
        &["--lim", "3"][..],
        &["--bogus"],
        &["--", "x"],
        &["--limit", "3", "--", "x"],
        &["--also", "--", "x"],
        &["--", "--", "x"],
        &["--"],
        &["x", "-3"],
        &["x", "--limit", "0"],
    ] {
        let mut args = vec!["search", "q"];
        args.extend(rest);
        // a query word first, so a refusal can only come from the guard on the options
        assert_eq!(run(&os(&args)), None, "{rest:?}");
    }
}

#[test]
fn each_deferred_flag_or_condition_returns_none() {
    for words in [
        &["q", "--deep"][..],
        &["q", "--all-projects"],
        &["q", "--project", "p"],
        &["q", "--limit", "0"],
        &["q", "--limit", "x"],
        &["q", "--links", "--offset", "2"],
        &["!!!"],
        &["q", "--also", "!!!"],
    ] {
        assert!(options(words).is_none(), "{words:?}");
    }
}

#[test]
fn native_flags_are_read() {
    let o = options(&[
        "cache",
        "--also",
        "index",
        "--limit",
        "3",
        "--offset",
        "1",
        "--scope",
        "memories",
        "--type",
        "knowledge",
        "--handles",
    ])
    .expect("native");
    assert_eq!(o.queries, ["cache", "index"]);
    assert!(o.also && o.handles);
    assert_eq!((o.limit, o.asked_limit, o.offset), (3, Some(3), 1));
    assert_eq!(o.scope, Where::Memories);
    assert_eq!(o.filter("type"), Some("knowledge"));
    assert_eq!(o.filter("topic"), None);
}

#[test]
fn the_default_note_limit_is_not_an_asked_limit() {
    let o = options(&["cache"]).expect("native");
    assert_eq!((o.limit, o.asked_limit, o.scope), (10, None, Where::All));
}
