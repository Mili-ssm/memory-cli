use super::{command, plan};
use crate::cli::argv;

#[test]
fn check_takes_paths_and_no_option() {
    assert!(command().try_get_matches_from(["mem check"]).is_ok());
    assert!(
        command()
            .try_get_matches_from(["mem check", "a", "b"])
            .is_ok()
    );
    assert!(
        command()
            .try_get_matches_from(["mem check", "--bogus"])
            .is_err()
    );
}

#[test]
fn the_words_decide_before_any_store_is_read() {
    assert_eq!(plan(&argv(&[])), Some(Vec::new()));
    assert_eq!(plan(&argv(&["a", "b"])), Some(vec!["a".into(), "b".into()]));
    assert!(plan(&argv(&["--help"])).is_none());
    assert!(plan(&argv(&["--bogus"])).is_none());
    assert!(plan(&argv(&["--", "a"])).is_none());
}
