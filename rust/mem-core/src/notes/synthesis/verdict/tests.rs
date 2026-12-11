use super::{has_invalid, is_summary, load, summary_is_clean};
use crate::notes::Stop;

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
fn a_file_that_does_not_load_cleanly_is_left_to_python() {
    let root = store_with("one.md", "---\ntopics: [a]\n---\n## Summary\n");
    assert!(matches!(load(root.path()), Err(Stop::Unsupported)));
    let none = tempfile::tempdir().expect("temp dir");
    assert!(load(none.path()).expect("no folder").is_empty());
}

#[test]
fn a_summary_is_clean_without_a_reference_or_code() {
    assert!(summary_is_clean(""));
    assert!(summary_is_clean("Plain words."));
    assert!(!summary_is_clean("A `code` word."));
    assert!(!summary_is_clean("It. [n](../knowledge/a/b.md)"));
}

#[test]
fn a_store_with_a_synthesis_python_gives_an_error_is_invalid() {
    let root = store_with("one.md", &format!("{HEAD}## Intro\n\nx\n"));
    assert!(has_invalid(root.path()));
    let clean = store_with("one.md", &format!("{HEAD}## Summary\n\nx\n"));
    assert!(!has_invalid(clean.path()));
    // `one.md` is broken, so only the early return on `two.md` keeps the answer `false`.
    let unreadable = store_with("one.md", &format!("{HEAD}## Intro\n\nx\n"));
    std::fs::write(unreadable.path().join("syntheses/two.md"), b"\xff").expect("file");
    assert!(
        !has_invalid(unreadable.path()),
        "a file that is not UTF-8 is Python's to word"
    );
    let none = tempfile::tempdir().expect("temp dir");
    assert!(!has_invalid(none.path()));
}
