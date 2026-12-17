use super::{Options, Where, command, plan};
use crate::cli::Step;
use crate::cli::argv;

fn options(words: &[&str]) -> Option<Options> {
    let matches = command()
        .try_get_matches_from(std::iter::once("mem search").chain(words.iter().copied()))
        .expect("parses");
    Options::from_matches(&matches)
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
        assert!(plan(&argv(&args[1..])).is_none(), "{rest:?}");
    }
}

#[test]
fn a_query_help_and_the_environment_are_planned_without_a_store() {
    assert!(matches!(plan(&argv(&["--", "-x"])), Some(Step::Run(_))));
    assert!(matches!(plan(&argv(&["q", "-h"])), Some(Step::Help(_))));
}

#[test]
fn each_deferred_flag_or_condition_returns_none() {
    for words in [&["q", "--limit", "0"][..], &["q", "--limit", "x"]] {
        assert!(options(words).is_none(), "{words:?}");
    }
}

#[test]
fn the_options_python_s_check_args_refuses_are_worded_as_it_words_them() {
    for (words, message) in [
        (
            &["q", "--links", "--offset", "2"][..],
            "--offset cannot be used with --links",
        ),
        (
            &["!!!"],
            "query has no searchable words: use letters or digits",
        ),
        (
            &["q", "--also", "!!!"],
            "query has no searchable words: use letters or digits",
        ),
    ] {
        let o = options(words).expect("read");
        assert_eq!(o.refusal(), Some(message), "{words:?}");
    }
    assert_eq!(options(&["q", "--links"]).expect("read").refusal(), None);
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
fn the_projects_asked_for_are_read_in_order() {
    let o = options(&["q", "--project", "b", "--all-projects", "--project", "a"]).expect("native");
    assert_eq!(
        (o.projects, o.all_projects),
        (["b", "a"].map(String::from).to_vec(), true)
    );
    let plain = options(&["q"]).expect("native");
    assert_eq!((plain.projects.len(), plain.all_projects), (0, false));
}

#[test]
fn the_default_note_limit_is_not_an_asked_limit() {
    let o = options(&["cache"]).expect("native");
    assert_eq!((o.limit, o.asked_limit, o.scope), (10, None, Where::All));
}
