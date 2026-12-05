use super::{command, contiguous, split_args};
use crate::cli::is_day;
use std::ffi::OsString;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[test]
fn only_show_and_read_with_an_exact_root_are_taken() {
    let ok = os(&["show", "a.md"]);
    assert_eq!(split_args(&ok), Some((None, &ok[1..])));
    let with_root = os(&["--root", "/s", "read", "a"]);
    assert_eq!(split_args(&with_root), Some((Some("/s"), &with_root[3..])));
    let joined = os(&["--root=/s", "show", "a"]);
    assert_eq!(split_args(&joined), Some((Some("/s"), &joined[2..])));
    for other in [
        &["find", "x"][..],
        &["--ro", "/s", "show", "a"],
        &["--root", "-x", "show", "a"],
        &["--root", "/s"],
        &[],
        &["-h"],
    ] {
        assert_eq!(split_args(&os(other)), None, "{other:?}");
    }
}

#[test]
fn the_options_parse_as_argparse_defines_them() {
    let m = command()
        .try_get_matches_from([
            "mem show",
            "a",
            "b",
            "--sec",
            "X",
            "--section=Y",
            "--out",
            "--ranges",
        ])
        .unwrap();
    assert_eq!(m.get_many::<String>("paths").unwrap().count(), 2);
    assert_eq!(m.get_many::<String>("section").unwrap().count(), 2);
    assert!(m.get_flag("outline") && m.get_flag("ranges") && !m.get_flag("all"));
    assert!(command().try_get_matches_from(["mem show"]).is_err());
    assert!(
        command()
            .try_get_matches_from(["mem show", "a", "--nope"])
            .is_err()
    );
}

#[test]
fn positionals_split_by_an_option_are_not_contiguous() {
    let parse = |args: &[&str]| {
        let words = std::iter::once("mem show").chain(args.iter().copied());
        command().try_get_matches_from(words).unwrap()
    };
    assert!(contiguous(&parse(&["a", "b", "--outline"]), "paths"));
    assert!(contiguous(&parse(&["--section", "X", "a", "b"]), "paths"));
    assert!(!contiguous(&parse(&["a", "--outline", "b"]), "paths"));
    assert!(!contiguous(&parse(&["a", "--section", "X", "b"]), "paths"));
}

#[test]
fn a_clock_pin_is_taken_only_as_an_existing_day() {
    for ok in ["2026-12-05", "2024-02-29", "0001-01-01"] {
        assert!(is_day(ok), "{ok}");
    }
    for bad in [
        "2026-02-29",
        "2026-13-01",
        "20261205",
        "2026-1-05",
        "0000-01-01",
        "x",
        "+026-12-05",
        "2026-12-05 ",
    ] {
        assert!(!is_day(bad), "{bad}");
    }
}
