use super::{command, plan, run};
use mem_core::config::Env;
use std::ffi::OsString;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[test]
fn only_check_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "check"], &[]] {
        assert_eq!(run(&os(other)), None, "{other:?}");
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
    assert_eq!(plan(&os(&[]), &env), Some(Vec::new()));
    assert_eq!(
        plan(&os(&["a", "b"]), &env),
        Some(vec!["a".into(), "b".into()])
    );
    assert!(plan(&os(&["--help"]), &env).is_none());
    assert!(plan(&os(&["--bogus"]), &env).is_none());
    assert!(plan(&os(&["--", "a"]), &env).is_none());
    let sandboxed = Env::from_pairs([("MEM_SANDBOX", "1")]);
    assert!(plan(&os(&[]), &sandboxed).is_none());
}
