use super::{Request, plan, run, shown};
use crate::cli::argv;
use mem_core::config::Env;
use std::path::Path;

fn request(rest: &[&str]) -> Option<Request> {
    plan(&argv(rest), &Env::default())
}

#[test]
fn only_stats_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "stats"], &[]] {
        assert_eq!(run(&argv(other)), None, "{other:?}");
    }
}

#[test]
fn the_words_decide_before_any_store_is_read() {
    let asked = request(&[]).expect("the default mode");
    assert!(!asked.orphans && asked.paths.is_empty());
    let asked = request(&["--orphans", "a", "b"]).expect("paths after the flag");
    assert!(asked.orphans && asked.paths == ["a", "b"]);
    assert!(request(&["a", "b", "--orphans"]).is_some());
    for rest in [
        &["a"][..],               // PATH needs --orphans: argparse's usage error
        &["a", "--orphans", "b"], // argparse refuses the second group
        &["--orph"],              // an abbreviation
        &["--orphans=1"],
        &["--bogus"],
        &["--help"],
        &["-h"],
        &["--"],
        &["--orphans", "--"],
    ] {
        assert!(plan(&argv(rest), &Env::default()).is_none(), "{rest:?}");
    }
}

#[test]
fn a_root_prints_as_pathlib_prints_it_or_is_left_to_python() {
    // pathlib prints a `/` as `\` on Windows, so a root holding one goes to Python there
    assert_eq!(shown(Path::new("/a/b")), (!cfg!(windows)).then_some("/a/b"));
    assert_eq!(shown(Path::new("store")), Some("store"));
    for odd in ["/a/b/", "./a", "/a//b", "/a/./b", "//a"] {
        assert_eq!(shown(Path::new(odd)), None, "{odd}");
    }
}
