use super::{command, plan, run};
use crate::cli::Step;
use crate::cli::argv;
use mem_core::config::Env;

#[test]
fn only_index_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "index"], &[]] {
        assert_eq!(run(&argv(other)), None, "{other:?}");
    }
}

#[test]
fn index_takes_no_arguments() {
    assert!(command().try_get_matches_from(["mem index"]).is_ok());
    for bad in [&["extra"][..], &["--bogus"]] {
        let words = std::iter::once("mem index").chain(bad.iter().copied());
        assert!(command().try_get_matches_from(words).is_err(), "{bad:?}");
    }
}

#[test]
fn the_environment_and_the_words_decide_before_any_store_is_read() {
    let env = Env::default();
    assert!(matches!(plan(&argv(&[]), &env), Some(Step::Run(()))));
    assert!(matches!(
        plan(&argv(&["--help"]), &env),
        Some(Step::Help(_))
    ));
    for rest in [&["--"][..], &["extra"], &["--bogus"]] {
        assert!(plan(&argv(rest), &env).is_none(), "{rest:?}");
    }
    assert!(plan(&argv(&[]), &Env::from_pairs([("MEM_SANDBOX", "1")])).is_none());
}
