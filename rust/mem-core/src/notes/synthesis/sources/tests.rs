use super::{NO_SOURCES, State, Target, accepts, note_origin, problems};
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
        "A.\n\nSources: [1], experience 2026-12-01\n",
        "A `code[3]` [4].\n\nSources: experience 2026-12-01\n",
        "A.\n\nSources: experience 2026-12-01é\n",
        "A.\n\nSources: éexperience 2026-12-01\n",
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

/// A note that exists unless its name says it does not (`none`) or leaves the store (`out`).
fn stored(target: &str) -> Option<Target> {
    let file = target.split('#').next()?;
    let state = if file.contains("out") {
        State::Outside
    } else if file.contains("none") {
        State::Missing
    } else {
        State::Note
    };
    Some(Target {
        path: PathBuf::from(file),
        state,
    })
}

fn said(text: &str) -> Vec<String> {
    problems(text, &stored).expect("judged")
}

#[test]
fn the_problems_of_a_part_are_worded_in_the_order_python_gives_them() {
    assert_eq!(said("A.\n\nSources: experience 2026-12-01\n").len(), 0);
    let numbers = said("A [3] and [3] and [4](x).\n\nSources: experience 2026-12-01\n");
    assert_eq!(numbers.len(), 1);
    assert!(numbers[0].starts_with("[3] is how `mem show` prints a reference, not text to store"));
    assert_eq!(
        said("A.\n"),
        [
            "the part must end with a `Sources:` line citing a note link, an https URL or `experience <date>`"
        ]
    );
    assert_eq!(
        said("A [1].\n\nSources: nothing\n")[1],
        "the `Sources:` line has no relative Markdown link to a note, https URL or `experience <date>`"
    );
    let found = said(
        "One.[b](../knowledge/c/b.md) [a](../knowledge/c/a.md) Two.\n\n[a](../knowledge/c/a.md) Three.\n\nSources: [a](../knowledge/c/a.md), [x](../knowledge/c/none.md), [y](../out.md), [x](../knowledge/c/none.md)\n",
    );
    assert_eq!(
        found,
        [
            "reference ../knowledge/c/b.md names a note that is not on the `Sources:` line: add the note to the `Sources:` line or remove the reference",
            "reference ../knowledge/c/a.md has no sentence before it on its line: a reference stands after the sentence it supports, on the same line",
            "source ../knowledge/c/none.md is not an existing note of the store",
            "source ../out.md points outside the store",
            "source ../knowledge/c/none.md is not an existing note of the store",
        ]
    );
}

#[test]
fn a_combining_mark_is_judged_as_python_judges_it() {
    // Expected values from `validate_section` of `syntheses/document.py` on the same parts.
    for text in [
        "A \u{301} [b](c.md).\n\nSources: experience 2026-12-01\n",
        "A.\n\nSources: experience 2026-12-01 \u{301}\n",
    ] {
        assert_eq!(said(text), Vec::<String>::new(), "{text:?}");
    }
    let found = said("A \u{301} [3].\n");
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].starts_with("[3] is how `mem show` prints a reference, not text to store"));
}

#[test]
fn a_percent_escape_into_a_hash_names_the_decoded_note_as_python_does() {
    // Expected values from `validate_section` of `syntheses/document.py` on the same parts.
    let text = "A.[n](../knowledge/a/b%23.md)\n\nSources: [n](../knowledge/a/ba.md)\n";
    let found = said(text);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("reference ../knowledge/a/b#.md names a note"));
}

#[test]
fn a_part_with_only_blank_lines_lacks_its_sources_line() {
    assert_eq!(problems("  \n", &stored).expect("judged"), [NO_SOURCES]);
}

#[test]
fn a_part_with_code_carriage_returns_or_known_accents_is_judged() {
    for text in [
        "A `code[3]`.\n\nSources: experience 2026-12-01\n",
        "```\nx[3]\n```\n\nSources: experience 2026-12-01\n",
        "A.\r\n\r\nSources: experience 2026-12-01\r\n",
        "A \u{e9} [b](c.md).\n\nSources: experience 2026-12-01 \u{e9}\n",
        "A\rB.\n\nSources: experience 2026-12-01\n",
    ] {
        assert!(accepts(text, &file_of), "{text:?}");
    }
    let found = problems("A `x` [3] \u{e9}.\n\nSources: nothing\n", &stored).expect("judged");
    assert_eq!(found.len(), 2, "{found:?}");
}

#[test]
fn an_escape_decoded_into_a_replacement_character_is_judged() {
    let text = "A.[n](../knowledge/a/b%ff.md)\n\nSources: [n](../knowledge/a/ba.md)\n";
    let found = problems(text, &stored).expect("judged");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("reference ../knowledge/a/b\u{fffd}.md names a note"));
}

#[test]
fn a_reference_is_unquoted_a_second_time_as_python_does() {
    // Python resolves `references()` targets, already unquoted, and unquotes them again: `a%2541` names `aA`.
    let text = "A.[x](../knowledge/a/a%2541.md)\n\nSources: [x](../knowledge/a/aA.md)\n";
    assert_eq!(said(text), Vec::<String>::new());
    // The `Sources:` target is unquoted once only, so it stays `a%41`.
    let text = "A.[x](../knowledge/a/a%2541.md)\n\nSources: [x](../knowledge/a/a%2541.md)\n";
    let found = said(text);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("reference ../knowledge/a/a%41.md names a note"));
    // `%25u` decodes into `%u`, which stays as it is.
    let text = "A.[x](../knowledge/a/a%25u.md)\n\nSources: [x](../knowledge/a/a%25u.md)\n";
    assert_eq!(said(text), Vec::<String>::new());
}

#[test]
fn an_escaped_link_is_judged_by_its_unquoted_file() {
    let text = "A.[n](../knowledge/a/b%61.md) B.[n](../knowledge/a/ba.md)\n\nSources: [n](../knowledge/a/%62a.md)\n";
    assert_eq!(
        problems(text, &stored).expect("judged"),
        Vec::<String>::new()
    );
}

#[test]
fn the_origin_of_a_note_follows_the_kinds_of_source_the_part_cites() {
    for (line, origin) in [
        ("Sources: experience 2026-12-01", Some("experience")),
        ("Sources: experience 2026-13-45", Some("literature")),
        (
            "Sources: https://e.org/a, experience 2026-12-01",
            Some("literature"),
        ),
        ("Sources: [x](https://e.org)", Some("literature")),
        ("Sources: [n](../knowledge/a/b.md)", Some("literature")),
        (
            "Sources: [r](../research/a/b.md), experience 2026-12-01",
            Some("research"),
        ),
        (
            "Sources: [r](../research/a/b.md), [l](../literature/a/b.md)",
            Some("literature"),
        ),
        (
            "Sources: [n](../knowledge/a/b.md), experience 2026-12-01",
            Some("experience"),
        ),
        (
            "Sources: [n](b.md), experience 2026-12-01",
            Some("experience"),
        ),
        ("Sources: [n](..\\knowledge\\a\\b.md)", None),
        ("Sources: [n](//research/a/b.md)", None),
    ] {
        assert_eq!(note_origin(&format!("A.\n\n{line}\n")), origin, "{line}");
    }
    assert_eq!(note_origin("No sources line.\n"), Some("literature"));
}
