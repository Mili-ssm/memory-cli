use super::{count_notes, fit, is_superseded, memory_rows, newest_first};
use crate::memories::{Memory, Scope};
use std::cmp::Ordering;
use std::path::Path;

fn memory(handle: &str, kind: &'static str, observed: &str, created: Option<&str>) -> Memory {
    let mut m = Memory::base(Scope::Project, handle);
    m.kind = kind;
    m.observed = observed.to_owned();
    m.created = created.map(str::to_owned);
    m.claim = format!("claim of {handle}");
    m
}

fn put(root: &Path, rel: &str, text: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folders");
    std::fs::write(path, text).expect("written");
}

#[test]
fn the_current_situation_comes_first_then_the_most_observed_then_the_newest_then_by_handle() {
    let mut all = [
        memory("e", "lesson", "9", Some("2026-01-01")),
        memory("d", "lesson", "10", Some("2026-01-01")),
        memory("c", "lesson", "10", Some("2026-02-01")),
        memory("b", "lesson", "10", None),
        memory("a", "lesson", "10", None),
        memory("z", "state", "1", None),
    ];
    all.sort_by(newest_first);
    let order: Vec<&str> = all.iter().map(|m| m.handle.as_str()).collect();
    // `10` is more than `9` (numbers, not text); an undated memory sorts as `date.min`
    assert_eq!(order, ["z", "c", "d", "a", "b", "e"]);
    assert_eq!(
        newest_first(&all[0], &all[0]),
        Ordering::Equal,
        "a memory ties with itself"
    );
}

#[test]
fn a_row_squeezes_the_claim_and_cuts_it_at_a_hundred_characters() {
    let mut long = memory("long", "decision", "1", Some("2026-03-04"));
    long.claim = format!("  wide\t\n spaced   {}  ", "é".repeat(120));
    let undated = memory("plain", "state", "1", None);
    let rows = memory_rows(&[&long, &undated]);
    assert_eq!(
        rows[0].chars().count(),
        "  m:long [decision, 2026-03-04] ".chars().count() + 101
    );
    assert!(rows[0].starts_with("  m:long [decision, 2026-03-04] wide spaced ééé"));
    assert!(rows[0].ends_with("é…"));
    assert_eq!(rows[1], "  m:plain [state, undated] claim of plain");
}

#[test]
fn the_fit_drops_rows_until_the_text_without_the_rules_is_short_enough() {
    let lines = vec!["head".to_owned()];
    let extra = vec!["rule".to_owned()];
    let rows: Vec<String> = (0..10)
        .map(|n| format!("  row {n} {}", "x".repeat(300)))
        .collect();
    let text = fit(&lines, &extra, &rows, 50);
    // 4 rows of 309 characters and the tail line fit 1,500, a fifth does not; the rules block does not count
    assert!(text.starts_with("head\nrule\n  row 0 "));
    assert_eq!(text.matches("\n  row ").count(), 4);
    assert!(text.ends_with("  … and 6 more: mem search \"<words>\" --scope memories"));
    let all = fit(&lines, &extra, &rows[..2], 50);
    assert!(!all.contains('…'));
    assert_eq!(
        fit(&lines, &extra, &rows[..2], 1)
            .matches("\n  row ")
            .count(),
        1
    );
    let none = fit(&lines, &[], &["x".repeat(2000)], 5);
    assert_eq!(
        none,
        "head\n  … and 1 more: mem search \"<words>\" --scope memories"
    );
}

#[test]
fn a_superseded_note_is_told_by_the_first_characters_of_its_frontmatter() {
    let root = tempfile::tempdir().expect("tempdir");
    let cases: [(&str, &[u8], bool); 9] = [
        ("a", b"---\nclaim: x\nsuperseded_by: y\n---\nbody\n", true),
        ("b", b"---\nsuperseded_by: y\n---\n", true),
        ("c", b"---\r\nclaim: x\r\nsuperseded_by: y\r\n---\r\n", true),
        ("d", b"---\rclaim: x\rsuperseded_by: y\r---\r", true),
        ("e", b"---\nclaim: x\n---\nsuperseded_by: y\n", false),
        ("f", b"---\nmeta:\n  superseded_by: y\n---\n", false),
        ("g", b"claim: x\nsuperseded_by: y\n", false),
        ("h", b"---\nclaim: \xff\nsuperseded_by: y\n---\n", true),
        ("i", b"\xef\xbb\xbf---\nsuperseded_by: y\n---\n", true),
    ];
    for (name, text, expected) in cases {
        put(root.path(), &format!("{name}.md"), text);
        assert_eq!(
            is_superseded(&root.path().join(format!("{name}.md"))),
            expected,
            "{name}"
        );
    }
    let late = format!(
        "---\nclaim: {}\nsuperseded_by: y\n---\n",
        "x".repeat(17_000)
    );
    put(root.path(), "late.md", late.as_bytes());
    assert!(
        !is_superseded(&root.path().join("late.md")),
        "past 16,384 characters"
    );
    // the window counts characters, not bytes: multibyte text before the line still leaves it inside or pushes it out
    for (name, pad, expected) in [("in", 16_384 - 40, true), ("out", 16_384 - 10, false)] {
        let text = format!("---\nclaim: {}\nsuperseded_by: y\n---\n", "é".repeat(pad));
        put(root.path(), &format!("{name}.md"), text.as_bytes());
        assert_eq!(
            is_superseded(&root.path().join(format!("{name}.md"))),
            expected,
            "{name}"
        );
    }
    // an `é` whose two bytes fall either side of the 16 KB chunk edge, the closing fence just inside the window or
    // pushed out of it by characters after it
    for (name, after, expected) in [("edge-in", 0, true), ("edge-out", 6, false)] {
        let text = format!(
            "---\nsuperseded_by: y\nclaim: {}{}é{}\n---\n",
            "é".repeat(9),
            "x".repeat(16_337),
            "x".repeat(after)
        );
        assert_eq!(
            text.as_bytes()[16_383],
            0xC3,
            "an é starts one byte before the edge"
        );
        put(root.path(), &format!("{name}.md"), text.as_bytes());
        assert_eq!(
            is_superseded(&root.path().join(format!("{name}.md"))),
            expected,
            "{name}"
        );
    }
    assert!(!is_superseded(&root.path().join("missing.md")));
    assert!(!is_superseded(root.path()), "a folder cannot be read");
}

#[test]
fn notes_are_counted_by_name_in_the_folders_python_globs() {
    let store = tempfile::tempdir().expect("tempdir");
    let root = store.path();
    put(root, "knowledge/a/one.md", b"---\nclaim: x\n---\n");
    put(
        root,
        "knowledge/a/old.md",
        b"---\nsuperseded_by: one\n---\n",
    );
    put(root, "knowledge/a/README.md", b"---\nclaim: index\n---\n");
    put(root, "knowledge/a/.hidden.md", b"---\nclaim: x\n---\n");
    put(root, "knowledge/a/notes.txt", b"not a note");
    put(root, "knowledge/loose.md", b"---\nclaim: x\n---\n");
    put(root, "literature/b/paper.md", b"---\nclaim: x\n---\n");
    put(root, "research/r/README.md", b"---\nclaim: x\n---\n");
    put(
        root,
        "research/old/README.md",
        b"---\nsuperseded_by: r\n---\n",
    );
    put(root, "research/r/other.md", b"---\nclaim: x\n---\n");
    std::fs::create_dir_all(root.join("knowledge/a/folder.md")).expect("folder");
    // one.md, .hidden.md, the folder named like a note (opening it fails, so it counts), paper.md, research/r
    assert_eq!(count_notes(root), 5);
}
