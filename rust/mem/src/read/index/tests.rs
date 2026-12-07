use super::{command, run};
use std::ffi::OsString;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[test]
fn only_index_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "index"], &[]] {
        assert_eq!(run(&os(other)), None, "{other:?}");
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
