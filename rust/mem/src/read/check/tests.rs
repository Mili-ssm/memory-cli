use super::{command, plan, run};
use crate::cli::argv;
use mem_core::config::Env;

#[test]
fn only_check_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "check"], &[]] {
        assert_eq!(run(&argv(other)), None, "{other:?}");
    }
}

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
fn the_environment_and_the_words_decide_before_any_store_is_read() {
    let env = Env::default();
    assert_eq!(plan(&argv(&[]), &env), Some(Vec::new()));
    assert_eq!(
        plan(&argv(&["a", "b"]), &env),
        Some(vec!["a".into(), "b".into()])
    );
    assert!(plan(&argv(&["--help"]), &env).is_none());
    assert!(plan(&argv(&["--bogus"]), &env).is_none());
    assert!(plan(&argv(&["--", "a"]), &env).is_none());
    let sandboxed = Env::from_pairs([("MEM_SANDBOX", "1")]);
    assert!(plan(&argv(&[]), &sandboxed).is_none());
}
