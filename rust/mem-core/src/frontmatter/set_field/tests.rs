//! Expected texts are what `common._set_field` returns (generated from the Python function).

use super::{SetFieldError, set_field};
use crate::yaml::Value;

fn s(text: &str) -> Value {
    Value::Str(text.to_owned())
}

fn list(items: &[&str]) -> Value {
    Value::List(items.iter().map(|item| s(item)).collect())
}

fn set(text: &str, key: &str, value: &Value) -> String {
    set_field(text, key, Some(value)).expect("a field Python writes whole")
}

#[test]
fn a_present_field_is_replaced_in_place_with_its_continuation_lines() {
    assert_eq!(
        set("---\na: 1\nb: x\n---\nbody\n", "b", &s("new")),
        "---\na: 1\nb: new\n---\nbody\n"
    );
    assert_eq!(
        set(
            "---\na: 1\nb:\n  - x\n  - y\nc: 3\n---\nbody\n",
            "b",
            &list(&["p", "q"])
        ),
        "---\na: 1\nb: [p, q]\nc: 3\n---\nbody\n"
    );
    assert_eq!(
        set("---\nab: 1\na: 2\n---\n", "a", &Value::Int("5".into())),
        "---\nab: 1\na: 5\n---\n"
    );
}

#[test]
fn an_absent_field_goes_last() {
    assert_eq!(
        set("---\na: 1\n---\nbody\n", "c", &s("yes")),
        "---\na: 1\nc: 'yes'\n---\nbody\n"
    );
    assert_eq!(
        set("---\n---\nbody", "k", &s("café ✓")),
        "---\nk: café ✓\n---\nbody"
    );
}

#[test]
fn none_removes_the_field_and_its_items() {
    let text = "---\na: 1\nb:\n- x\n- y\nc: 3\n---\nbody\n";
    assert_eq!(
        set_field(text, "b", None).as_deref(),
        Ok("---\na: 1\nc: 3\n---\nbody\n")
    );
    assert_eq!(set_field(text, "zz", None).as_deref(), Ok(text));
}

#[test]
fn every_other_byte_stays() {
    assert_eq!(
        set(
            "\u{feff}---\r\na: 1\r\nb: 2\r\n---  \r\nbody\r\n",
            "a",
            &s("x: y")
        ),
        "\u{feff}---\r\na: 'x: y'\r\nb: 2\r\n---  \r\nbody\r\n"
    );
    assert_eq!(set("---\na: 1\n---", "a", &s("z")), "---\na: z\n---");
    assert_eq!(
        set("---\na: 1\n\nb: 2\n---\n", "a", &list(&["x", "y z"])),
        "---\na: [x, y z]\n\nb: 2\n---\n"
    );
}

#[test]
fn values_are_written_as_the_flow_dump_writes_them() {
    let at = |value: &Value| set("---\na: 1\n---\n", "a", value);
    assert_eq!(at(&s("2026-01-01")), "---\na: '2026-01-01'\n---\n");
    assert_eq!(at(&s("")), "---\na: ''\n---\n");
    assert_eq!(at(&s("it's")), "---\na: it's\n---\n");
    assert_eq!(at(&Value::Bool(true)), "---\na: true\n---\n");
    assert_eq!(
        at(&Value::Map(vec![(s("k"), s("v"))])),
        "---\na: {k: v}\n---\n"
    );
}

#[test]
fn a_digest_of_ten_digits_is_quoted_as_python_quotes_it() {
    // PyYAML's `safe_dump`: a decimal or `0b`/`0x` look-alike is quoted, a leading-zero or `e` string is not
    let at = |digest: &str| set("---\na: 1\n---\n", "a", &s(digest));
    assert_eq!(at("1234567890"), "---\na: '1234567890'\n---\n");
    assert_eq!(at("0b10101010"), "---\na: '0b10101010'\n---\n");
    assert_eq!(at("0123456789"), "---\na: 0123456789\n---\n");
    assert_eq!(at("1e34567890"), "---\na: 1e34567890\n---\n");
}

#[test]
fn a_text_without_frontmatter_is_refused() {
    assert_eq!(
        set_field("a: 1\n", "a", Some(&s("x"))),
        Err(SetFieldError::NoFrontmatter)
    );
}

#[test]
fn a_value_python_would_cut_is_not_written() {
    for value in [s("a\nb"), list(&["a\nb"]), s("a\u{2028}b"), s("a\rb")] {
        assert_eq!(
            set_field("---\na: 1\n---\n", "a", Some(&value)),
            Err(SetFieldError::MultiLine),
            "{value:?}"
        );
    }
}
