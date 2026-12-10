use super::{command, plan, render, run};
use crate::cli::Step;
use mem_core::config::Env;
use mem_core::notes::TopicRow;
use std::ffi::OsString;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[test]
fn only_topics_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "topics"], &[]] {
        assert_eq!(run(&os(other)), None, "{other:?}");
    }
}

#[test]
fn topics_takes_one_optional_id_and_no_option() {
    assert!(command().try_get_matches_from(["mem topics"]).is_ok());
    assert!(command().try_get_matches_from(["mem topics", "a"]).is_ok());
    for bad in [&["a", "b"][..], &["--bogus"], &["--he"]] {
        let words = std::iter::once("mem topics").chain(bad.iter().copied());
        assert!(command().try_get_matches_from(words).is_err(), "{bad:?}");
    }
}

#[test]
fn the_environment_and_the_words_decide_before_any_store_is_read() {
    let env = Env::default();
    assert!(matches!(plan(&os(&[]), &env), Some(Step::Run(None))));
    assert!(matches!(
        plan(&os(&["a"]), &env),
        Some(Step::Run(Some(id))) if id == "a"
    ));
    assert!(matches!(plan(&os(&["--help"]), &env), Some(Step::Help(_))));
    for rest in [&["--"][..], &["a", "b"], &["--bogus"], &["-1"]] {
        assert!(plan(&os(rest), &env).is_none(), "{rest:?}");
    }
    assert!(plan(&os(&[]), &Env::from_pairs([("MEM_SANDBOX", "1")])).is_none());
    assert!(plan(&os(&[]), &Env::from_pairs([("MEM_REQUIRE_PROTOCOL", "2")])).is_none());
}

#[test]
fn a_row_is_indented_by_depth_then_the_id_a_tab_and_the_count() {
    let row = |depth, id: &str, notes| TopicRow {
        depth,
        id: id.into(),
        notes,
    };
    assert_eq!(
        render(&[row(0, "a", 3), row(2, "c", 0)]),
        "a\t3\n    c\t0\n"
    );
}
