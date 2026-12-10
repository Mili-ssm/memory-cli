use super::{plan, run};
use crate::cli::argv;
use mem_core::config::Env;

#[test]
fn only_review_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "review"], &[]] {
        assert_eq!(run(&argv(other)), None, "{other:?}");
    }
}

#[test]
fn the_day_is_the_option_or_the_pinned_clock() {
    let pinned = Env::from_pairs([("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "2026-03-04")]);
    assert_eq!(plan(&argv(&[]), &pinned).as_deref(), Some("2026-03-04"));
    assert_eq!(
        plan(&argv(&["--today", "2030-01-02"]), &pinned).as_deref(),
        Some("2030-01-02")
    );
    assert_eq!(
        plan(&argv(&["--today=2030-01-02"]), &pinned).as_deref(),
        Some("2030-01-02")
    );
}

#[test]
fn what_python_words_is_left_to_it() {
    let env = Env::default();
    for rest in [
        &["--help"][..],
        &["--"],
        &["extra"],
        &["--today"],
        &["--today", "2026-02-30"],
        &["--today", "2026-1-1"],
        &["--today", "0000-01-01"],
        &["--today", "\u{661}\u{662}-01-01"],
        &["--tod", "2026-01-01"],
    ] {
        assert!(plan(&argv(rest), &env).is_none(), "{rest:?}");
    }
    assert!(plan(&argv(&[]), &Env::from_pairs([("MEM_SANDBOX", "1")])).is_none());
}
