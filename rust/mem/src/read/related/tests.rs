use super::plan;
use std::ffi::OsString;

fn words(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

#[test]
fn a_plain_call_is_native_with_its_defaults() {
    let request = plan(&words(&["a.md"])).unwrap();
    assert_eq!(
        (request.limit, request.mentions, request.superseded),
        (5, false, false)
    );
}

#[test]
fn what_argparse_words_is_left_to_python() {
    for call in [
        &[][..],
        &["--help"],
        &["a.md", "--limit", "0"],
        &["a.md", "--limit", "x"],
        &["a.md", "--detail", "bogus"],
        &["a.md", "b.md"],
        &["--", "a.md"],
    ] {
        assert!(plan(&words(call)).is_none(), "{call:?}");
    }
}

#[test]
fn an_abbreviation_is_read_as_argparse_reads_it() {
    let request = plan(&words(&["a.md", "--unl", "--lim", "2"])).unwrap();
    assert!(request.mentions);
    assert_eq!(request.limit, 2);
}
