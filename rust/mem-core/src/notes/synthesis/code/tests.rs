use super::{fence_marker, next_fence, span_end, without_code};

#[test]
fn a_fence_is_three_or_more_marks_after_at_most_three_spaces() {
    assert_eq!(fence_marker("```rust"), Some(b'`'));
    assert_eq!(fence_marker("   ~~~~"), Some(b'~'));
    for line in ["    ```", "``", "~`~", "x```", ""] {
        assert_eq!(fence_marker(line), None, "{line:?}");
    }
}

#[test]
fn a_fence_closes_with_its_own_marker_only() {
    let open = next_fence(None, b'`');
    assert_eq!(open, Some(b'`'));
    assert_eq!(next_fence(open, b'~'), open);
    assert_eq!(next_fence(open, b'`'), None);
}

#[test]
fn a_span_closes_with_a_run_of_its_own_length() {
    assert_eq!(span_end("`a` b", 0), Some(3));
    assert_eq!(span_end("`` a ` b ``", 0), Some(11));
    assert_eq!(span_end("`a``b`", 0), Some(6));
    assert_eq!(span_end("`a", 0), None);
    assert_eq!(span_end("`a``", 0), None);
}

#[test]
fn the_code_text_goes_before_the_numbers_are_read() {
    for (text, plain) in [
        ("a `b[1]` c", "a  c"),
        ("a [1`x`] c", "a [1] c"),
        ("```\nx[1]\n~~~ tail\nz", "\nz"),
        ("```\nx[1]\n", "`\nx[1]\n"),
        ("~~~\nx\n", "~~~\nx\n"),
        ("a ` b\nc ` d", "a ` b\nc ` d"),
        ("  ```\nx\n  ```\n", "  `\nx\n  `\n"),
    ] {
        assert_eq!(without_code(text), plain, "{text:?}");
    }
}
