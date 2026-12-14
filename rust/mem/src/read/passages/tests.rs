use super::{plan, stem};
use std::ffi::OsString;

fn words(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

#[test]
fn a_plain_call_is_native_with_its_defaults() {
    let request = plan(&words(&["a.md", "some words"])).unwrap();
    assert_eq!((request.count, request.words), (5, 500));
}

#[test]
fn what_argparse_words_is_left_to_python() {
    for call in [
        &[][..],
        &["--help"],
        &["a.md"],
        &["a.md", "q", "--count", "0"],
        &["a.md", "q", "--words", "x"],
        &["a.md", "q", "--count", "99999999999999999999"],
        &["a.md", "q", "--count", "9223372036854775808"],
        &["a.md", "q", "extra"],
        &["--", "a.md", "q"],
    ] {
        assert!(plan(&words(call)).is_none(), "{call:?}");
    }
}

#[test]
fn an_abbreviation_is_read_as_argparse_reads_it() {
    let request = plan(&words(&["a.md", "q", "--co", "2", "--wo", "9"])).unwrap();
    assert_eq!((request.count, request.words), (2, 9));
}

#[test]
fn the_stem_is_pathlibs_where_the_two_agree() {
    assert_eq!(
        stem("literature/q/smith.2020.md").as_deref(),
        Some("smith.2020")
    );
    assert_eq!(stem("smith").as_deref(), Some("smith"));
    assert_eq!(stem("q/smith.md/").as_deref(), Some("smith"));
    assert_eq!(stem("q/.").as_deref(), Some("q"));
    for odd in ["", "..", ".hidden", "a."] {
        assert_eq!(stem(odd), None, "{odd:?}");
    }
}
