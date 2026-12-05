use super::{command, count, run};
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

#[test]
fn a_count_is_plain_digits_and_anything_else_is_pythons_to_judge() {
    let text = |s: &str| Some(s.to_owned());
    assert_eq!(count(None, 50), Some(50));
    assert_eq!(count(text("007").as_ref(), 50), Some(7));
    for odd in [
        "",
        "-1",
        "+4",
        "1_0",
        " 4",
        "\u{663}",
        "99999999999999999999999",
    ] {
        assert_eq!(count(text(odd).as_ref(), 50), None, "{odd:?}");
    }
}
