use super::{Options, Where, command, plan, run};
use crate::cli::Step;
use mem_core::config::Env;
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
fn the_plan_hands_what_argparse_words_to_python_before_the_store_is_resolved() {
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
        assert!(plan(&os(&args[1..]), &Env::default()).is_none(), "{rest:?}");
    }
}

#[test]
fn a_query_help_and_the_environment_are_planned_without_a_store() {
    let env = Env::default();
    assert!(matches!(plan(&os(&["--", "-x"]), &env), Some(Step::Run(_))));
    assert!(matches!(plan(&os(&["q", "-h"]), &env), Some(Step::Help(_))));
    let sandbox = Env::from_pairs([("MEM_SANDBOX", "1")]);
    assert!(plan(&os(&["q"]), &sandbox).is_none());
}

#[test]
fn each_deferred_flag_or_condition_returns_none() {
    for words in [
        &["q", "--all-projects"][..],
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
    assert!(o.also && o.handles && !o.deep);
    assert!(options(&["q", "--deep"]).expect("native").deep);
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
