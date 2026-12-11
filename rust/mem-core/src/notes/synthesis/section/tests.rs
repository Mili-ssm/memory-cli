use super::{Refused, add, append, parse};

const FILE: &str = "---\ntitle: T\ntopics: [a]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n## Summary\n\nWhat.\n\n## Basics\n\nOld.\n\nSources: experience 2026-11-30\n";
const TODAY: &str = "2026-12-06";

#[allow(clippy::unnecessary_wraps, reason = "the shape of a `Check`")]
fn yes(_: &str) -> Result<(), Refused> {
    Ok(())
}

fn message(why: &str) -> Result<(), Refused> {
    Err(Refused::Message(why.to_owned()))
}

#[test]
fn the_sections_of_a_file_are_read_with_their_text() {
    let doc = parse(FILE).expect("loads");
    let seen: Vec<(&str, &str)> = doc
        .sections
        .iter()
        .map(|s| (s.handle.as_str(), s.text.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            ("summary", "What."),
            ("basics", "Old.\n\nSources: experience 2026-11-30")
        ]
    );
    for odd in [
        FILE.replace('\n', "\r\n"),
        format!("{FILE}\n## Résumé\n"),
        FILE.replace("## Summary", "## Intro"),
    ] {
        assert!(parse(&odd).is_err(), "{odd:?}");
    }
}

#[test]
fn a_section_goes_at_the_end_and_the_date_moves() {
    let made = add(
        FILE,
        ("  Hot   path ", "Text.\n\nSources: x\n"),
        TODAY,
        &yes,
    )
    .expect("added");
    assert_eq!(made.handle, "hot-path");
    assert!(made.text.contains("updated: '2026-12-06'\n"));
    assert!(
        made.text
            .ends_with("experience 2026-11-30\n\n## Hot path\n\nText.\n\nSources: x\n")
    );
    let bare = FILE.trim_end_matches('\n');
    let made = add(bare, ("H", "T\n"), TODAY, &yes).expect("added");
    assert!(made.text.ends_with("2026-11-30\n\n## H\n\nT\n"));
}

#[test]
fn an_add_python_refuses_is_worded_and_one_this_port_does_not_judge_is_not() {
    let bad = |_: &str| message("p1; p2");
    assert_eq!(
        add(FILE, ("H", "T\n"), TODAY, &bad).unwrap_err(),
        Refused::Message("p1; p2".to_owned())
    );
    for (heading, text, why) in [
        (
            "Basics",
            "T",
            "a section with the handle 'basics' already exists",
        ),
        (
            "summary",
            "T",
            "a section with the handle 'summary' already exists",
        ),
        ("!!", "T", "the heading has no letters or digits"),
        ("", "T", "the heading has no letters or digits"),
        ("H", "\n\n", "the section text is empty"),
        (
            "H",
            "x\n## Inner  \n",
            "the text contains a `## Inner` heading: a section is one heading and its text",
        ),
    ] {
        assert_eq!(
            add(FILE, (heading, text), TODAY, &yes).unwrap_err(),
            Refused::Message(why.to_owned()),
            "{heading} {text}"
        );
    }
    for (heading, text) in [
        ("Ruta crítica", "T"),
        ("H", "### Inner\n"),
        ("H", "##Inner\n"),
        ("H", "```\n## Inner\n```\n"),
    ] {
        assert!(
            matches!(
                add(FILE, (heading, text), TODAY, &yes),
                Err(Refused::Unjudged(_))
            ),
            "{heading} {text}"
        );
    }
}

#[test]
fn text_is_appended_before_the_sources_line_and_new_sources_join_it() {
    let made = append(
        FILE,
        (
            "queues",
            "basics",
            "More.\n\nSources: experience 2026-12-01, https://e.org, experience 2026-11-30",
        ),
        TODAY,
        &yes,
    )
    .expect("appended");
    assert_eq!(made.handle, "basics");
    assert!(made.text.ends_with(
        "## Basics\n\nOld.\n\nMore.\n\nSources: experience 2026-11-30, experience 2026-12-01, https://e.org\n"
    ));
    let summary = append(FILE, ("q", "summary", "More.\n"), TODAY, &|_| {
        message("unused")
    })
    .expect("appended");
    assert!(
        summary
            .text
            .contains("## Summary\n\nWhat.\n\nMore.\n\n## Basics")
    );
}

#[test]
fn an_append_python_refuses_is_worded() {
    for (section, text, why) in [
        ("nowhere", "More.\n", "no section 'nowhere' in s:queues"),
        (
            "basics",
            "Sources: experience 2026-11-30\n",
            "the text to append adds nothing",
        ),
        ("basics", "\n", "the text to append is empty"),
        (
            "basics",
            "## Inner\n",
            "the text contains a `## Inner` heading: a section is one heading and its text",
        ),
    ] {
        assert_eq!(
            append(FILE, ("queues", section, text), TODAY, &yes).unwrap_err(),
            Refused::Message(why.to_owned()),
            "{section} {text}"
        );
    }
    let twice = format!("{FILE}\n## Basics\n\nAgain.\n");
    assert_eq!(
        append(&twice, ("queues", "basics", "More.\n"), TODAY, &yes).unwrap_err(),
        Refused::Message(
            "the handle 'basics' is repeated in s:queues: rename one heading first".to_owned()
        )
    );
    let bad = |_: &str| message("p1; p2");
    assert_eq!(
        append(FILE, ("queues", "basics", "More.\n"), TODAY, &bad).unwrap_err(),
        Refused::Message("p1; p2".to_owned())
    );
}
