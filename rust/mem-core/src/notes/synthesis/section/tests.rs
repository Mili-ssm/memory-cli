use super::{add, append, parse};

const FILE: &str = "---\ntitle: T\ntopics: [a]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n## Summary\n\nWhat.\n\n## Basics\n\nOld.\n\nSources: experience 2026-11-30\n";
const TODAY: &str = "2026-12-06";

fn yes(_: &str) -> bool {
    true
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
fn an_add_python_refuses_or_this_port_does_not_judge_is_refused() {
    let no = |_: &str| false;
    assert!(add(FILE, ("H", "T\n"), TODAY, &no).is_err());
    for (heading, text) in [
        ("Basics", "T"),
        ("!!", "T"),
        ("Ruta crítica", "T"),
        ("H", "\n\n"),
        ("H", "## Inner\n"),
        ("H", "### Inner\n"),
    ] {
        assert!(
            add(FILE, (heading, text), TODAY, &yes).is_err(),
            "{heading} {text}"
        );
    }
}

#[test]
fn text_is_appended_before_the_sources_line_and_new_sources_join_it() {
    let made = append(
        FILE,
        (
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
    let summary = append(FILE, ("summary", "More.\n"), TODAY, &|_| false).expect("appended");
    assert!(
        summary
            .text
            .contains("## Summary\n\nWhat.\n\nMore.\n\n## Basics")
    );
}

#[test]
fn an_append_python_refuses_is_refused() {
    for (section, text) in [
        ("nowhere", "More.\n"),
        ("basics", "Sources: experience 2026-11-30\n"),
        ("basics", "\n"),
        ("basics", "## Inner\n"),
    ] {
        assert!(
            append(FILE, (section, text), TODAY, &yes).is_err(),
            "{section} {text}"
        );
    }
    let twice = format!("{FILE}\n## Basics\n\nAgain.\n");
    assert!(append(&twice, ("basics", "More.\n"), TODAY, &yes).is_err());
}
