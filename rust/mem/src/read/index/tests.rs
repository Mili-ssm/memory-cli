use super::{command, plan};
use crate::cli::Step;
use crate::cli::argv;

#[test]
fn index_takes_no_arguments() {
    assert!(command().try_get_matches_from(["mem index"]).is_ok());
    for bad in [&["extra"][..], &["--bogus"]] {
        let words = std::iter::once("mem index").chain(bad.iter().copied());
        assert!(command().try_get_matches_from(words).is_err(), "{bad:?}");
    }
}

#[test]
fn the_words_decide_before_any_store_is_read() {
    assert!(matches!(plan(&argv(&[])), Some(Step::Run(()))));
    assert!(matches!(plan(&argv(&["--help"])), Some(Step::Help(_))));
    for rest in [&["--"][..], &["extra"], &["--bogus"]] {
        assert!(plan(&argv(rest)).is_none(), "{rest:?}");
    }
}
