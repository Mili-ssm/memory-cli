use super::{command, plan, render};
use crate::cli::Step;
use crate::cli::argv;
use mem_core::notes::TopicRow;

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
fn the_words_decide_before_any_store_is_read() {
    assert!(matches!(plan(&argv(&[])), Some(Step::Run(None))));
    assert!(matches!(
        plan(&argv(&["a"])),
        Some(Step::Run(Some(id))) if id == "a"
    ));
    assert!(matches!(plan(&argv(&["--help"])), Some(Step::Help(_))));
    for rest in [&["--"][..], &["a", "b"], &["--bogus"], &["-1"]] {
        assert!(plan(&argv(rest)).is_none(), "{rest:?}");
    }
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
