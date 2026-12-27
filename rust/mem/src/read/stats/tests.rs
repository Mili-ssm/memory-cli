use super::{Request, plan};
use crate::cli::argv;

fn request(rest: &[&str]) -> Option<Request> {
    plan(&argv(rest))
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
        assert!(plan(&argv(rest)).is_none(), "{rest:?}");
    }
}
