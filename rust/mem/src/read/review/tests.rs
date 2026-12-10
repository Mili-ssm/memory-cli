use super::{plan, run};
use mem_core::config::Env;
use std::ffi::OsString;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[test]
fn only_review_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "review"], &[]] {
        assert_eq!(run(&os(other)), None, "{other:?}");
    }
}

#[test]
fn the_day_is_the_option_or_the_pinned_clock() {
    let pinned = Env::from_pairs([("MEM_TEST_CLOCK", "1"), ("MEM_TODAY", "2026-03-04")]);
    assert_eq!(plan(&os(&[]), &pinned).as_deref(), Some("2026-03-04"));
    assert_eq!(
        plan(&os(&["--today", "2030-01-02"]), &pinned).as_deref(),
        Some("2030-01-02")
    );
    assert_eq!(
        plan(&os(&["--today=2030-01-02"]), &pinned).as_deref(),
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
        assert!(plan(&os(rest), &env).is_none(), "{rest:?}");
    }
    assert!(plan(&os(&[]), &Env::from_pairs([("MEM_SANDBOX", "1")])).is_none());
}
