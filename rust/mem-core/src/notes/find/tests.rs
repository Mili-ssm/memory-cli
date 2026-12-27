use super::{Detail, Filters, Stop, format_hit, matching_notes, short_handles, snippet, types};
use crate::notes::test_support::write;
use crate::notes::topics::{Topics, TopicsError, TopicsFailure, unknown_topic_message};
use std::path::Path;

fn store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "topics.yaml",
        "a: {}\nb: {parent: a}\nc: {parent: b}\n",
    );
    write(
        root,
        "knowledge/a/claim-one.md",
        "---\nclaim: One\ntopics: [c]\nconfidence: high\nlevel: basic\ndisputed: true\n---\n\n## Claim\n\nBody.\n",
    );
    write(
        root,
        "knowledge/a/claim-old.md",
        "---\nclaim: Old\ntopics: [a]\nconfidence: low\nsuperseded_by: claim-one\n---\nx\n",
    );
    write(
        root,
        "literature/a/2020-x-paper.md",
        "---\ntitle: Paper\nyear: 2020\nkind: paper\nlevel: basic\n---\n## TL;DR\n\nShort.\n",
    );
    write(root, "knowledge/a/bad.md", "no frontmatter\n");
    dir
}

fn rels(root: &Path, filters: &Filters) -> Vec<String> {
    matching_notes(root, filters)
        .unwrap()
        .notes
        .into_iter()
        .map(|n| n.rel)
        .collect()
}

#[test]
fn a_filter_keeps_the_types_it_implies() {
    let all = Filters::default();
    assert_eq!(types(&all), ["literature", "knowledge", "research"]);
    let level = Filters {
        level: Some("basic"),
        ..Filters::default()
    };
    assert_eq!(types(&level), ["literature", "knowledge"]);
    let both = Filters {
        kind: Some("paper"),
        confidence: Some("high"),
        ..Filters::default()
    };
    assert_eq!(types(&both), [] as [&str; 0]);
}

#[test]
fn notes_are_filtered_by_field_topic_and_supersession() {
    let dir = store();
    let root = dir.path();
    let plain = rels(root, &Filters::default());
    assert_eq!(
        plain,
        ["knowledge/a/claim-one.md", "literature/a/2020-x-paper.md"]
    );
    let all = Filters {
        superseded: true,
        ..Filters::default()
    };
    assert_eq!(rels(root, &all).len(), 3);
    let topic = |t| Filters {
        topic: Some(t),
        superseded: true,
        ..Filters::default()
    };
    assert_eq!(
        rels(root, &topic("a")).len(),
        2,
        "a note of a child topic is under its ancestor"
    );
    assert_eq!(rels(root, &topic("c")), ["knowledge/a/claim-one.md"]);
    let confidence = Filters {
        confidence: Some("high"),
        ..Filters::default()
    };
    assert_eq!(rels(root, &confidence), ["knowledge/a/claim-one.md"]);
}

#[test]
fn an_unreadable_note_is_skipped_with_a_warning() {
    let dir = store();
    let matched = matching_notes(dir.path(), &Filters::default()).unwrap();
    assert_eq!(
        matched.warnings,
        [
            "mem: skipping knowledge/a/bad.md: missing frontmatter block (file must start with '---')"
        ]
    );
}

#[test]
fn a_note_with_a_yaml_error_is_skipped_with_its_reason() {
    let dir = store();
    write(
        dir.path(),
        "knowledge/a/dup.md",
        "---\nclaim: A\nclaim: B\n---\nx\n",
    );
    let matched = matching_notes(dir.path(), &Filters::default()).unwrap();
    assert!(matched.warnings.contains(
        &"mem: skipping knowledge/a/dup.md: invalid YAML in frontmatter: found duplicate key 'claim'".to_owned()
    ));
    write(dir.path(), "knowledge/a/odd.md", "---\nclaim: [\n---\nx\n");
    let matched = matching_notes(dir.path(), &Filters::default()).unwrap();
    assert!(matched.warnings.contains(
        &"mem: skipping knowledge/a/odd.md: invalid YAML in frontmatter: did not find expected node content"
            .to_owned()
    ));
    // no YAML error may end a listing, whatever its cause
    for (name, yaml) in [
        ("anchor", "claim: &x ["),
        ("alias", "claim: *x"),
        ("tag", "claim: !foo x"),
        ("control", "claim: \"\u{1}\""),
        ("key", "? [a]\n: 1"),
    ] {
        let rel = format!("knowledge/a/{name}.md");
        write(dir.path(), &rel, &format!("---\n{yaml}\n---\nx\n"));
        let matched = matching_notes(dir.path(), &Filters::default()).unwrap();
        let skipped = format!("mem: skipping {rel}: invalid YAML in frontmatter: ");
        assert!(
            matched.warnings.iter().any(|w| w.starts_with(&skipped)),
            "{name}"
        );
        assert!(!matched.notes.is_empty(), "{name}");
    }
}

#[test]
fn topic_problems_are_a_message() {
    let dir = store();
    let ask = |topic| {
        matching_notes(
            dir.path(),
            &Filters {
                topic: Some(topic),
                ..Filters::default()
            },
        )
        .unwrap_err()
    };
    assert_eq!(
        ask("c-x"),
        Stop::Message(
            "unknown topic c-x: close ids: c; for free text use: mem search \"c x\" (ids: topics.yaml)"
                .into()
        )
    );
    assert_eq!(
        ask("É-x"),
        Stop::Message(
            "unknown topic É-x: for free text use: mem search \"É x\" (ids: topics.yaml)".into()
        )
    );
    std::fs::remove_file(dir.path().join("topics.yaml")).unwrap();
    assert_eq!(
        matching_notes(dir.path(), &Filters::default()).unwrap_err(),
        Stop::Message("topics.yaml is missing".into())
    );
    std::fs::write(dir.path().join("topics.yaml"), "a: [\n").unwrap();
    assert_eq!(
        Topics::load_worded(dir.path()).unwrap_err(),
        TopicsFailure {
            error: TopicsError::Message(
                "invalid YAML in topics.yaml: did not find expected node content".into()
            ),
            line: 2
        }
    );
    std::fs::write(dir.path().join("topics.yaml"), "a: {}\na: {}\n").unwrap();
    assert_eq!(
        Topics::load_worded(dir.path()).unwrap_err(),
        TopicsFailure {
            error: TopicsError::Message(
                "invalid YAML in topics.yaml: found duplicate key 'a'".into()
            ),
            line: 2
        }
    );
    assert_eq!(
        Topics::from_text("1: {}").unwrap_err(),
        TopicsError::Message("the topic id 1 in topics.yaml is not text: put it in quotes".into())
    );
}

#[test]
fn the_topic_tree_ends_a_walk_at_a_cycle_or_an_unknown_parent() {
    let topics =
        Topics::from_text("a: {parent: b}\nb: {parent: a}\nc: {parent: zz}\nd: {parent: a}\n")
            .unwrap();
    let mut under_a: Vec<&str> = topics.descendants("a").into_iter().collect();
    under_a.sort_unstable();
    assert_eq!(under_a, ["a", "b", "d"]);
    assert_eq!(topics.descendants("zz").len(), 1);
    assert_eq!(
        unknown_topic_message("zz", &topics),
        "unknown topic zz: for free text use: mem search \"zz\" (ids: topics.yaml)"
    );
}

#[test]
fn each_detail_prints_its_lines() {
    let dir = store();
    let notes = matching_notes(dir.path(), &Filters::default())
        .unwrap()
        .notes;
    let (knowledge, literature) = (&notes[0], &notes[1]);
    let show = |note, detail, name| format_hit(note, detail, name);
    assert_eq!(
        show(knowledge, Detail::Paths, Some("claim-one")),
        ["claim-one"]
    );
    assert_eq!(
        show(knowledge, Detail::Titles, None),
        ["knowledge/a/claim-one.md\tOne  [disputed]"]
    );
    assert_eq!(
        show(knowledge, Detail::Facts, None),
        [
            "knowledge/a/claim-one.md\tOne",
            "  confidence: high [disputed] \u{b7} level: basic"
        ]
    );
    assert_eq!(show(knowledge, Detail::Snippet, None)[2..], ["  Body."]);
    assert_eq!(show(knowledge, Detail::Summary, None)[2..], ["  Body."]);
    assert_eq!(
        show(literature, Detail::Summary, None),
        [
            "literature/a/2020-x-paper.md\tPaper",
            "  year: 2020 \u{b7} kind: paper \u{b7} level: basic",
            "  Short."
        ]
    );
}

#[test]
fn a_snippet_skips_the_title_headings_tables_and_fences() {
    let dir = store();
    let mut note = matching_notes(dir.path(), &Filters::default())
        .unwrap()
        .notes
        .remove(0);
    note.body = "One\n# H\n|-|:-|\n```\ncode\n```\n  real   line  \n".into();
    let lines: Vec<&str> = note.body.lines().collect();
    assert_eq!(snippet(&note, &lines, &[], None), "real line");
    note.body = format!("{}\n", "é".repeat(300));
    let lines: Vec<&str> = note.body.lines().collect();
    let cut = snippet(&note, &lines, &[], None);
    assert_eq!(cut.chars().count(), 200);
    assert!(cut.ends_with('\u{2026}'));
}

#[test]
fn a_handle_is_shortened_to_the_first_unique_prefix_of_two_words_or_more() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["alpha-beta-one", "alpha-beta-two", "alpha-gamma", "solo"] {
        write(
            dir.path(),
            &format!("knowledge/a/{name}.md"),
            "---\nclaim: x\n---\n",
        );
    }
    let handles = short_handles(dir.path());
    let short = |name: &str| handles[&format!("knowledge/a/{name}.md")].as_str();
    assert_eq!(short("alpha-beta-one"), "alpha-beta-one");
    assert_eq!(short("alpha-gamma"), "alpha-gamma");
    assert_eq!(short("solo"), "solo");
}
