use super::{command, run};
use std::ffi::OsString;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[test]
fn only_find_with_an_exact_root_is_taken() {
    for other in [&["show", "a"][..], &["--ro", "/s", "find"], &[]] {
        assert_eq!(run(&os(other)), None, "{other:?}");
    }
}

#[test]
fn the_options_parse_as_argparse_defines_them() {
    let m = command()
        .try_get_matches_from(["mem find", "--ty", "knowledge", "--hand", "--limit=4"])
        .unwrap();
    assert_eq!(m.get_one::<String>("type").unwrap(), "knowledge");
    assert!(m.get_flag("handles") && !m.get_flag("superseded"));
    assert_eq!(m.get_one::<String>("detail").unwrap(), "titles");
    for bad in [
        &["--type", "nothing"][..],
        &["--bogus"],
        &["--s", "x"],
        &["extra"],
        &["--detail"],
    ] {
        let words = std::iter::once("mem find").chain(bad.iter().copied());
        assert!(command().try_get_matches_from(words).is_err(), "{bad:?}");
    }
}
