use super::{is_summary, load, topics_of_broken};

const HEAD: &str =
    "---\ntitle: One\ntopics: [a]\ncreated: 2026-11-07\nupdated: 2026-11-07\n---\n\n";

fn store_with(name: &str, text: &str) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(root.path().join("syntheses")).expect("folder");
    std::fs::write(root.path().join("syntheses").join(name), text).expect("file");
    root
}

#[test]
fn a_clean_synthesis_gives_its_handle_topics_and_section_lines() {
    let root = store_with(
        "one.md",
        &format!("{HEAD}## Summary\n\nx\n\n## Part A\n\ny\n"),
    );
    let loaded = load(root.path()).expect("loads");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].handle, "one");
    assert_eq!(loaded[0].rel, "syntheses/one.md");
    assert_eq!(loaded[0].topics, ["a"]);
    let sections: Vec<_> = loaded[0]
        .sections
        .iter()
        .map(|s| (s.handle.as_str(), s.line))
        .collect();
    assert_eq!(sections, [("summary", 8), ("part-a", 12)]);
    assert!(is_summary(&loaded[0].sections[0].handle));
}

#[test]
fn a_file_that_does_not_load_cleanly_is_skipped() {
    let root = store_with("one.md", "---\ntopics: [a]\n---\n## Summary\n");
    assert!(load(root.path()).expect("loads").is_empty());
    let none = tempfile::tempdir().expect("temp dir");
    assert!(load(none.path()).expect("no folder").is_empty());
}

#[test]
fn a_broken_synthesis_still_tells_its_topics_when_its_list_reads() {
    let root = store_with("one.md", &format!("{HEAD}## Intro\n\nx\n"));
    let one = root.path().join("syntheses/one.md");
    assert!(topics_of_broken(&one).is_some());
    std::fs::write(&one, "no frontmatter\n").expect("file");
    assert_eq!(topics_of_broken(&one), None);
}
