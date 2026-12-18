use super::{Refused, add, append, cleaned, parse, renamed, without};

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
    // Expected values come from `load_one` of `syntheses/document.py` on the same files: a CR stays in the text,
    // a heading without a handle is a section with the handle "", and a file not opening with the summary is refused.
    let crlf = FILE.replace('\n', "\r\n");
    let seen: Vec<(String, String)> = parse(&crlf)
        .expect("loads")
        .sections
        .iter()
        .map(|s| (s.handle.clone(), s.text.clone()))
        .collect();
    assert_eq!(
        seen,
        [
            ("summary".to_owned(), "\r\nWhat.\r\n\r".to_owned()),
            (
                "basics".to_owned(),
                "\r\nOld.\r\n\r\nSources: experience 2026-11-30\r".to_owned()
            )
        ]
    );
    let han = format!("{FILE}\n## 日本語\n");
    let doc = parse(&han).expect("loads");
    let last = doc.sections.last().expect("section");
    assert_eq!((last.handle.as_str(), last.text.as_str()), ("", ""));
    assert!(parse(&FILE.replace("## Summary", "## Intro")).is_err());
    let accented = format!("{FILE}\n## Résumé\n");
    let doc = parse(&accented).expect("a heading with an accent is read");
    assert_eq!(doc.sections.last().expect("section").handle, "resume");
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
    assert_eq!(
        add(FILE, ("Ruta crítica", "T"), TODAY, &yes)
            .expect("accent")
            .handle,
        "ruta-critica"
    );
    // Python drops the letters ASCII folding leaves out: `syntheses/edit.py` gives the handle "ruta".
    assert_eq!(
        add(FILE, ("Ruta \u{131}", "T"), TODAY, &yes)
            .expect("added")
            .handle,
        "ruta"
    );
    // `document._H2` takes `### x` and `##x` for text, so Python accepts them.
    for text in ["### Inner\n", "##Inner\n"] {
        assert!(add(FILE, ("H", text), TODAY, &yes).is_ok(), "{text}");
    }
    assert!(matches!(
        add(FILE, ("H", "```\n## Inner\n```\n"), TODAY, &yes),
        Err(Refused::Unjudged(_))
    ));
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
fn a_sources_line_with_accents_is_split_as_python_splits_it() {
    // `experience\b` is a word boundary of Unicode: `experiencé` opens no entry, `experience` before a space does.
    let made = append(
        FILE,
        (
            "queues",
            "basics",
            "More.\n\nSources: [\u{e9}](a.md),\u{a0}experience 2026-12-01, experienc\u{e9} 2026-12-02",
        ),
        TODAY,
        &yes,
    )
    .expect("appended");
    assert!(made.text.ends_with(
        "Sources: experience 2026-11-30, [\u{e9}](a.md), experience 2026-12-01, experienc\u{e9} 2026-12-02\n"
    ), "{}", made.text);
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

const THREE: &str = "---\ntitle: T\ntopics: [a]\ncreated: '2026-12-01'\nupdated: 2026-12-02\n---\n\n## Summary\n\nWhat.\n\n## One\n\nA.\n\n## Two\n\nB.\n";

fn refusal<T: std::fmt::Debug>(got: Result<T, Refused>) -> String {
    match got {
        Err(Refused::Message(message)) => message,
        other => panic!("not a refusal of Python's: {other:?}"),
    }
}

#[test]
fn a_heading_is_replaced_in_place_and_the_day_moves() {
    let edited = renamed(THREE, ("s", "one"), "  The   First ", TODAY).expect("renamed");
    assert_eq!(edited.handle, "the-first");
    assert_eq!(
        edited.text,
        THREE
            .replace("## One", "## The First")
            .replace("2026-12-02", "'2026-12-06'")
    );
    // the same handle under a new title is a rename, not a clash
    let same = renamed(THREE, ("s", "one"), "ONE!", TODAY).expect("renamed");
    assert_eq!(same.handle, "one");
}

#[test]
fn a_rename_python_refuses_is_worded() {
    let words =
        |section: &str, heading: &str| refusal(renamed(THREE, ("s", section), heading, TODAY));
    assert_eq!(words("none", "X"), "no section 'none' in s:s");
    assert_eq!(
        words("summary", "X"),
        "the summary cannot be renamed or removed"
    );
    assert_eq!(words("one", "!!"), "the heading has no letters or digits");
    assert_eq!(
        words("one", "Two"),
        "a section with the handle 'two' already exists"
    );
    assert_eq!(
        words("one", "Summary"),
        "a section with the handle 'summary' already exists"
    );
    let twice = THREE.replace("## Two", "## One");
    assert_eq!(
        refusal(renamed(&twice, ("s", "one"), "X", TODAY)),
        "the handle 'one' is repeated in s:s: rename one heading by hand"
    );
    assert_eq!(
        renamed(THREE, ("s", "one"), "Año", TODAY)
            .expect("accent")
            .handle,
        "ano"
    );
    assert_eq!(
        words("one", "日本語"),
        "the heading has no letters or digits"
    );
    assert_eq!(
        words("one", "\u{131}"),
        "the heading has no letters or digits"
    );
    assert_eq!(
        renamed(THREE, ("s", "one"), "\u{130}\u{df}\u{fb01}", TODAY)
            .expect("folded")
            .handle,
        "ifi"
    );
}

#[test]
fn a_section_is_taken_out_with_its_text_and_the_file_ends_in_one_newline() {
    let middle = without(THREE, ("s", "one"), TODAY).expect("removed");
    assert_eq!(
        middle,
        THREE
            .replace("## One\n\nA.\n\n", "")
            .replace("2026-12-02", "'2026-12-06'")
    );
    let last = without(&format!("{THREE}\n\n"), ("s", "two"), TODAY).expect("removed");
    assert_eq!(
        last,
        THREE
            .replace("\n## Two\n\nB.\n", "")
            .replace("2026-12-02", "'2026-12-06'")
    );
    assert_eq!(
        refusal(without(THREE, ("s", "summary"), TODAY)),
        "the summary cannot be renamed or removed"
    );
}

#[test]
fn the_date_is_bumped_keeping_the_carriage_return_of_its_line() {
    use super::bumped;
    let crlf = "---\r\ntitle: T\r\nupdated: 2026-12-02\r\n---\r\n\r\n## Summary\r\n";
    assert_eq!(
        bumped(crlf, "2026-12-14"),
        crlf.replace("updated: 2026-12-02", "updated: '2026-12-14'")
    );
    // `[^\r\n]*(?=\r?$)` does not match a line with a CR inside: the next `updated:` line is the one changed
    let inner = "---\nupdated: a\rb\nupdated: 2026-12-02\n---\n";
    assert_eq!(
        bumped(inner, "2026-12-14"),
        "---\nupdated: a\rb\nupdated: '2026-12-14'\n---\n"
    );
}

#[test]
fn the_text_is_cleaned_as_python_clean_does() {
    for (text, want) in [
        ("B\r\nC", "B\nC"),
        ("\r\n\r\nB\r\n\r\n", "B"),
        ("\nB\r\r\n\n", "B\r"),
        ("B\rC\n", "B\rC"),
        ("\n\n", ""),
    ] {
        assert_eq!(&*cleaned(text), want, "{text:?}");
    }
}
