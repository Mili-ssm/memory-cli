use super::accepts;
use std::path::PathBuf;

/// A target as `part.rs` resolves it: without its anchor.
fn file_of(target: &str) -> Option<PathBuf> {
    target.split('#').next().map(PathBuf::from)
}

fn no(_: &str) -> Option<PathBuf> {
    None
}

#[test]
fn a_part_that_cites_experience_a_url_or_a_note_is_accepted() {
    for text in [
        "A.\n\nSources: experience 2026-12-01\n",
        "A.\n\nSources: https://example.org/a.\n",
        "A.\n\nSources: [x](https://e.org)\n",
        "A.\n\nSources: [n](../knowledge/a/b.md)\n",
        "A.\n\nSources: [1](https://e.org), experience 2026-12-01 [open\n\n",
        "Sources: experience 2026-12-01",
    ] {
        assert!(accepts(text, &file_of), "{text:?}");
    }
}

#[test]
fn a_part_python_may_refuse_or_this_port_does_not_judge_is_not() {
    for text in [
        "A.\n",
        "A.\n\nSources: nothing\n",
        "A.\n\nSources: inexperience 2026-12-01\n",
        "A.\n\nSources: experience 2026-12-011\n",
        "A.\n\nSources: experience 2026-02-30\n",
        "A.\n\nSources: see https://, x\n",
        "A.[n](../knowledge/a/b.md)\n\nSources: experience 2026-12-01\n",
        "[n](../knowledge/a/b.md) A.\n\nSources: [n](../knowledge/a/b.md)\n",
        "A [3] b.\n\nSources: experience 2026-12-01\n",
        "A é [b](c.md).\n\nSources: experience 2026-12-01\n",
        "A.\n\nSources: [1], experience 2026-12-01\n",
        "A `code`.\n\nSources: experience 2026-12-01\n",
        "A.\n\nSources: experience 2026-12-01 é\n",
        "A.\r\n\r\nSources: experience 2026-12-01\n",
        "  \n",
    ] {
        assert!(!accepts(text, &file_of), "{text:?}");
    }
}

#[test]
fn a_note_link_must_name_a_note() {
    let text = "A.\n\nSources: [n](../knowledge/a/b.md), experience 2026-12-01\n";
    assert!(!accepts(text, &no));
    let seen = std::cell::RefCell::new(Vec::new());
    let note = |target: &str| {
        seen.borrow_mut().push(target.to_owned());
        Some(PathBuf::from(target))
    };
    assert!(accepts(text, &note));
    assert_eq!(*seen.borrow(), ["../knowledge/a/b.md"]);
    // an `https` link and an anchor name no note
    assert!(accepts(
        "A.\n\nSources: [x](https://e.org), [y](#top), experience 2026-12-01\n",
        &no
    ));
}

#[test]
fn references_must_be_on_the_sources_line() {
    let line = "Sources: [n](../knowledge/a/b.md)\n";
    for text in [
        "A.[n](../knowledge/a/b.md)\n\n",
        "A [b](c.md) and [n](../knowledge/./a/b.md).\n\n",
        "A.[n](../knowledge/a/b.md#top) B.\nD [m](../knowledge/a/b.md) C.\n\n",
    ] {
        assert!(accepts(&format!("{text}{line}"), &file_of), "{text:?}");
    }
    assert!(!accepts(
        &format!("A.[o](../knowledge/a/o.md)\n\n{line}"),
        &file_of
    ));
}
