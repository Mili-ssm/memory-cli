use super::{Library, first_paragraph};

const HEAD: &str =
    "---\ntitle: Cache notes\ntopics: [a]\ncreated: 2026-11-07\nupdated: 2026-11-07\n---\n\n";

fn store(files: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(root.path().join("syntheses")).expect("folder");
    for (name, body) in files {
        std::fs::write(
            root.path().join("syntheses").join(name),
            format!("{HEAD}{body}"),
        )
        .expect("file");
    }
    root
}

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

#[test]
fn first_paragraph_stops_at_a_blank_line_and_hides_a_sources_line() {
    assert_eq!(first_paragraph("one\ntwo\n\nthree"), "one\ntwo");
    assert_eq!(first_paragraph("one\n \t\nthree"), "one");
    assert_eq!(first_paragraph("  one\n"), "one");
    assert_eq!(first_paragraph("Sources: [a](b.md)\n\ntext"), "");
}

#[test]
fn sections_need_half_the_terms_and_rank_heading_matches_first() {
    let root = store(&[
        (
            "b.md",
            "## Summary\n\nx\n\n## Retry queue\n\nbackoff and cache\n\n## Other\n\ncache queue retry words\n",
        ),
        ("a.md", "## Summary\n\nretry\n"),
    ]);
    let library = Library::load(root.path()).expect("loads");
    let hits = library.matching(&words("retry queue zzz"));
    let found: Vec<_> = hits
        .iter()
        .map(|h| (h.handle.as_str(), h.section.as_str(), h.heading.as_str()))
        .collect();
    // 2 terms are enough (3 terms need 2): the heading match first, then the one holding both in its paragraph
    assert_eq!(
        found,
        [("b", "retry-queue", "Retry queue"), ("b", "other", "Other")]
    );
    assert_eq!(hits[0].title, "Cache notes");
    assert_eq!(library.matching(&words("the")).len(), 0);
}
