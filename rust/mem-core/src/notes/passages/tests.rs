use super::{literature_rels, passages, source_text};
use std::fs;

#[test]
fn windows_start_half_a_window_apart_and_the_last_reaches_the_end() {
    let text = (1..=25)
        .map(|n| format!("w{n}"))
        .collect::<Vec<_>>()
        .join(" ");
    let found = passages(&text, "w25", 5, 10);
    assert_eq!(found.total, 25);
    let spans: Vec<_> = found.windows.iter().map(|w| (w.first, w.last)).collect();
    assert_eq!(spans, [(16, 25)]);
    let all = passages(&text, "w5 w9 w14 w22", 5, 10);
    let spans: Vec<_> = all.windows.iter().map(|w| (w.first, w.last)).collect();
    assert_eq!(spans, [(1, 10), (6, 15), (11, 20), (16, 25)]);
}

#[test]
fn the_best_windows_come_back_in_document_order() {
    let text = "alpha filler filler filler beta beta beta filler filler filler alpha alpha";
    let found = passages(text, "alpha", 2, 4);
    let spans: Vec<_> = found.windows.iter().map(|w| (w.first, w.last)).collect();
    assert_eq!(spans.len(), 2);
    assert!(spans[0].0 < spans[1].0);
}

#[test]
fn an_empty_text_or_a_miss_has_no_window() {
    let empty = passages("", "x", 5, 10);
    assert_eq!((empty.total, empty.windows), (0, vec![]));
    assert_eq!(passages("one two three", "absent", 5, 10).windows, vec![]);
}

#[test]
fn the_ascii_separators_split_words_as_python_does() {
    assert_eq!(passages("a\u{1c}b\u{85}c\u{a0}d", "a", 5, 10).total, 4);
}

#[test]
fn the_largest_text_is_the_source_and_a_md_counts_only_without_a_txt() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(".sources/paper");
    fs::create_dir_all(&folder).unwrap();
    assert_eq!(source_text(dir.path(), "paper").unwrap(), None);
    fs::write(folder.join("a.md"), "long markdown text").unwrap();
    assert_eq!(
        source_text(dir.path(), "paper").unwrap().unwrap().name,
        "a.md"
    );
    fs::write(folder.join("b.txt"), "x").unwrap();
    fs::write(folder.join("c.txt"), "x").unwrap();
    assert_eq!(
        source_text(dir.path(), "paper").unwrap().unwrap().name,
        "b.txt"
    );
    fs::write(folder.join("c.txt"), "xx").unwrap();
    assert_eq!(
        source_text(dir.path(), "paper").unwrap().unwrap().name,
        "c.txt"
    );
    assert_eq!(source_text(dir.path(), "other").unwrap(), None);
}

#[test]
fn only_literature_notes_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    for rel in ["literature/q/a.md", "knowledge/q/b.md"] {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "not even frontmatter").unwrap();
    }
    let rels = literature_rels(dir.path()).unwrap();
    assert_eq!(rels.into_iter().collect::<Vec<_>>(), ["literature/q/a.md"]);
}
