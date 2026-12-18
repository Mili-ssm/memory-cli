use super::{Stream, plan, printed_bytes, stem};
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

/// `Path(name).stem` of Python 3.12, from `uv run --python 3.12 --no-project python`.
#[test]
fn the_stem_is_python_3_12s() {
    for (name, stem_of) in [
        ("", ""),
        ("missing.", "missing."),
        ("..", ".."),
        (".hidden", ".hidden"),
        ("a.b", "a"),
        ("a..", "a.."),
        ("...", "..."),
        ("x.tar.gz", "x.tar"),
        (".a.b", ".a"),
        ("a. ", "a"),
        ("a/b.", "b."),
        ("..a", "."),
        ("a.b/", "a"),
        ("q/.", "q"),
        ("./a.md", "a"),
        ("a//b.c", "b"),
        ("literature/q/smith.2020.md", "smith.2020"),
        ("a/.b.", ".b."),
        ("\u{e9}.\u{fc}.md", "\u{e9}.\u{fc}"),
    ] {
        assert_eq!(stem(name).as_deref(), Some(stem_of), "{name:?}");
    }
}

#[test]
fn a_stand_in_prints_as_the_byte_on_standard_output_and_as_its_escape_on_standard_error() {
    let text = format!("big{}.txt", char::from_u32(0x10_ffff).unwrap());
    assert_eq!(printed_bytes(&text, Stream::Out), b"big\xff.txt");
    assert_eq!(printed_bytes(&text, Stream::Err), b"big\\udcff.txt");
    assert_eq!(
        printed_bytes("caf\u{e9}", Stream::Out),
        "caf\u{e9}".as_bytes()
    );
}
