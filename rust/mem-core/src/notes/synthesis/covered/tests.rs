use super::{Covering, Unjudged, broken_reason, covered_by, front_of, topics_of};

fn file(head: &str, body: &str) -> String {
    format!("---\n{head}---\n\n{body}")
}

const HEAD: &str = "title: T\ntopics: [a, b]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n";

#[test]
fn a_synthesis_that_loads_gives_its_topics() {
    for body in [
        "## Summary\n\ntext\n",
        "intro\n\n##   Summary  \r\n",
        "```\n## Other\n```\n## SUMMARY\n",
        "~~~\n```\n## Other\n~~~\n## Summary\n",
    ] {
        assert_eq!(
            topics_of(&file(HEAD, body)),
            Ok(vec!["a".to_owned(), "b".to_owned()]),
            "{body:?}"
        );
    }
}

#[test]
fn the_title_is_stripped_as_python_strips_it() {
    let head = "title: '  Padded title \u{00a0}'\ntopics: [a]\ncreated: x\nupdated: y\n";
    assert_eq!(
        front_of(&file(head, "## Summary\n")),
        Ok(("Padded title".to_owned(), vec!["a".to_owned()]))
    );
}

#[test]
fn a_file_python_skips_with_an_error_is_not_judged() {
    let cases = [
        file(HEAD, "## Other\n\n## Summary\n"),
        file(HEAD, "no heading\n"),
        file(HEAD, "```\n## Summary\n"),
        file(HEAD, "##\tSummary\n"),
        file(HEAD, "## S\u{131}mmary\n"),
        file(
            "title: ''\ntopics: [a]\ncreated: x\nupdated: x\n",
            "## Summary\n",
        ),
        file(
            "title: T\ntopics: a\ncreated: x\nupdated: x\n",
            "## Summary\n",
        ),
        file(
            "title: T\ntopics: [1]\ncreated: x\nupdated: x\n",
            "## Summary\n",
        ),
        file(
            "title: T\ntopics: [a]\ncreated: 2026-12-01 10:00:00\nupdated: x\n",
            "## Summary\n",
        ),
        file("title: T\ntopics: [a]\nupdated: x\n", "## Summary\n"),
        file("title: T\ntopics: [a\n", "## Summary\n"),
        "no frontmatter\n## Summary\n".to_owned(),
    ];
    for text in cases {
        assert_eq!(topics_of(&text), Err(Unjudged), "{text:?}");
    }
}

#[test]
fn a_folder_gives_the_topics_of_each_markdown_file_by_handle() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(covered_by(&dir.path().join("none")), Ok(Vec::new()));
    std::fs::write(dir.path().join("b.md"), file(HEAD, "## Summary\n")).unwrap();
    std::fs::write(
        dir.path().join("a.md"),
        file(
            "title: T\ntopics: [c]\ncreated: x\nupdated: y\n",
            "## Summary\n",
        ),
    )
    .unwrap();
    std::fs::write(dir.path().join("note.txt"), "not a synthesis").unwrap();
    std::fs::create_dir(dir.path().join("dir.md")).unwrap();
    assert_eq!(
        covered_by(dir.path()),
        Ok(vec![
            Covering {
                handle: "a".into(),
                topics: vec!["c".into()]
            },
            Covering {
                handle: "b".into(),
                topics: vec!["a".into(), "b".into()]
            },
        ])
    );
}

#[test]
fn a_file_python_loads_with_an_error_is_skipped_when_the_error_is_certain() {
    for text in [
        file(HEAD, "## Other\n\n## Summary\n"),
        file(HEAD, "no heading\n"),
        file(HEAD, "```\n## Summary\n"),
        file(HEAD, "##\tSummary\n"),
        file(
            "title: ''\ntopics: [a]\ncreated: x\nupdated: x\n",
            "## Summary\n",
        ),
        file(
            "title: T\ntopics: a\ncreated: x\nupdated: x\n",
            "## Summary\n",
        ),
        file(
            "title: T\ntopics: [1]\ncreated: x\nupdated: x\n",
            "## Summary\n",
        ),
        file(
            "title: T\ntopics: [a]\ncreated: 2026-12-01 10:00:00\nupdated: x\n",
            "## Summary\n",
        ),
        file("title: T\ntopics: [a]\nupdated: x\n", "## Summary\n"),
        file("- a\n- b\n", "## Summary\n"),
        file("title: T\ntopics: [a\n", "## Summary\n"),
        "no frontmatter\n## Summary\n".to_owned(),
        "no frontmatter\r\n## Summary\n".to_owned(),
        file(HEAD, "## Other\n").replace('\n', "\r\n"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x.md"), &text).unwrap();
        assert_eq!(covered_by(dir.path()), Ok(Vec::new()), "{text:?}");
    }
}

#[test]
fn a_heading_of_a_letter_ascii_folding_drops_is_not_the_summary() {
    // `section_handle` of `syntheses/document.py` leaves "S\u{131}mmary" as "smmary": Python loads it with an error.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("x.md"), file(HEAD, "## S\u{131}mmary\n")).unwrap();
    assert_eq!(covered_by(dir.path()), Ok(Vec::new()));
}

#[test]
fn a_lone_carriage_return_in_the_frontmatter_is_a_line_break() {
    // `load` of `syntheses/document.py` on the same text gives the topics `a` and no error.
    let dir = tempfile::tempdir().unwrap();
    let text = file(
        "title: T\r\ntopics: [a]\rcreated: x\nupdated: x\n",
        "## Summary\n",
    );
    std::fs::write(dir.path().join("x.md"), text).unwrap();
    assert_eq!(
        covered_by(dir.path()),
        Ok(vec![Covering {
            handle: "x".to_owned(),
            topics: vec!["a".to_owned()],
        }])
    );
}

#[test]
fn the_error_of_a_broken_file_is_worded_as_python_words_it() {
    for (text, error) in [
        (
            "no frontmatter\n".to_owned(),
            "ValueError: no YAML frontmatter",
        ),
        (
            file("title: [oops\n", "## Summary\n"),
            "ParserError: while parsing a flow sequence",
        ),
        (
            file("- a\n", "## Summary\n"),
            "ValueError: frontmatter is not a mapping",
        ),
        (
            file(HEAD, "## Details\n").replace('\n', "\r\n"),
            "ValueError: the first section must be `## Summary`",
        ),
    ] {
        assert_eq!(broken_reason(&text), Ok(Some(error.to_owned())), "{text:?}");
    }
    assert_eq!(broken_reason(&file(HEAD, "## Summary\r\n")), Ok(None));
}
