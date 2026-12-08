use super::parse;
use mem_core::session::settle::Read;
use std::ffi::OsString;

fn words(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

#[test]
fn only_the_spellings_of_python_in_full_are_native() {
    assert_eq!(parse(&words(&["log"])), Some(Read::Log { all: false }));
    assert_eq!(
        parse(&words(&["log", "--all"])),
        Some(Read::Log { all: true })
    );
    assert_eq!(
        parse(&words(&["due", "--minutes", "1_0"])),
        Some(Read::Due { minutes: 10.0 })
    );
    for odd in [
        &["log", "--al"][..],
        &["log", "--all=1"],
        &["log", "--help"],
        &["due"],
        &["due", "--minutes"],
        &["due", "--minutes=5"],
        &["due", "--minutes", "-1"],
        &["due", "--minutes", "x"],
        &["due", "--min", "5"],
        &["pending"],
        &[],
    ] {
        assert_eq!(parse(&words(odd)), None, "{odd:?}");
    }
}
