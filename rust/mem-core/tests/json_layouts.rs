//! The layouts the stores and background jobs write, against what Python's `json.dumps` wrote for the same value
//! (`tests/golden/json_layouts`, made with CPython 3.12): one input read by [`parse_value_state`] and dumped in each
//! layout, with `NaN`, the infinities, a big integer, a lone surrogate and the stand-in of an invalid byte.

use mem_core::py::json::Mode;
use mem_core::py::json::dump::{Layout, dumps_with};
use mem_core::py::json::value::{PyValue, parse_value_state};
use std::fs;
use std::path::PathBuf;

fn golden(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden/json_layouts")
        .join(name);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn input(which: &str) -> PyValue {
    parse_value_state(&golden(&format!("{which}.input.json")))
        .expect("held")
        .expect("json")
}

const ASCII: Mode = Mode::AsciiSurrogateEscape;

/// (name, mode, layout, whether the value may hold a lone surrogate: a UTF-8 file cannot).
fn layouts() -> Vec<(&'static str, Mode, Layout, bool)> {
    vec![
        ("default_ascii", ASCII, Layout::default(), true),
        ("indent1_utf8", Mode::Utf8, Layout::indented(1), false),
        ("indent1_ascii", ASCII, Layout::indented(1), true),
        ("indent2_ascii", ASCII, Layout::indented(2), true),
        (
            "indent2_utf8_sorted",
            Mode::Utf8,
            Layout::indented(2).sorted(),
            false,
        ),
        (
            "indent1_ascii_sorted",
            ASCII,
            Layout::indented(1).sorted(),
            true,
        ),
        (
            "compact_utf8_sorted",
            Mode::Utf8,
            Layout::default().sorted().compact(),
            false,
        ),
    ]
}

#[test]
fn every_layout_is_what_python_wrote() {
    for (name, mode, layout, lone) in layouts() {
        let plain = input("plain");
        assert_eq!(
            dumps_with(&plain, mode, layout),
            golden(&format!("plain.{name}.json")),
            "plain.{name}"
        );
        if lone {
            assert_eq!(
                dumps_with(&input("lone"), mode, layout),
                golden(&format!("lone.{name}.json")),
                "lone.{name}"
            );
        }
    }
}

#[test]
fn the_stand_in_of_an_invalid_byte_is_the_one_lone_surrogate_python_holds() {
    // `os.fsdecode(b"/s/\xe9/log.txt")` is held with the stand-in character `\u{10ffe9}`
    let path = PyValue::Dict(vec![(
        "log".into(),
        PyValue::Str("/s/\u{10ffe9}/log.txt".into()),
    )]);
    assert_eq!(
        dumps_with(&path, ASCII, Layout::default()),
        golden("path.default_ascii.json")
    );
    assert_eq!(
        dumps_with(&path, ASCII, Layout::indented(2)),
        golden("path.indent2_ascii.json")
    );
}
