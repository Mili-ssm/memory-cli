use super::{Mode, casefold, headings, in_fence, key_facts, note_block, outline_ranges, sections};
use crate::yaml::{Profile, load};

fn lines(text: &str) -> Vec<&str> {
    text.split('\n').collect()
}

#[test]
fn fences_hide_headings_until_a_closing_fence_of_the_same_kind() {
    let text = "# A\n```\n## no\n~~~\n## still no\n```\n## B\n    ```\n## C";
    let l = lines(text);
    assert_eq!(headings(&l), vec![(0, 1), (6, 2), (8, 2)]);
    assert_eq!(in_fence(&l[..6]), vec![false, true, true, true, true, true]);
}

#[test]
fn a_heading_needs_one_to_four_hashes_a_blank_and_text() {
    let l = lines("#x\n##  y\n#####  z\n###\t t\n## \n####\tw");
    assert_eq!(headings(&l), vec![(1, 2), (3, 3), (5, 4)]);
}

#[test]
fn sections_come_in_note_order_and_missing_ones_are_named_after() {
    let l = lines("## B\nb\n## A\na\n### sub\ns");
    let wanted = vec![" a ".to_owned(), "Zed".to_owned(), "b".to_owned()];
    assert_eq!(
        sections(&l, &wanted),
        [
            "## B",
            "b",
            "## A",
            "a",
            "### sub",
            "s",
            "(no section \"Zed\")"
        ]
    );
}

#[test]
fn outline_ranges_count_words_and_end_before_a_heading_of_the_same_level() {
    let l = lines("# T\nx y\n## A\none two three\n### a1\nz\n## B\nw\n\n");
    assert_eq!(
        outline_ranges(&l, 5),
        [
            "5-12\t15w\t# T",
            "7-10\t8w\t## A",
            "9-10\t3w\t### a1",
            "11-12\t3w\t## B"
        ]
    );
}

#[test]
fn casefold_is_the_full_unicode_folding() {
    assert_eq!(
        casefold("Stra\u{df}e \u{3a3}\u{3c2}"),
        "strasse \u{3c3}\u{3c3}"
    );
    assert_eq!(casefold("\u{fb01}x \u{149} \u{17f}"), "fix \u{2bc}n s");
}

fn meta(yaml: &str) -> crate::yaml::Value {
    load(yaml, Profile::Hub).unwrap()
}

#[test]
fn key_facts_follow_the_type_skip_nulls_and_flag_a_disputed_confidence() {
    let m = meta("confidence: low\nupdated: 2026-11-07\nlevel:\ndisputed: true\n");
    assert_eq!(
        key_facts("knowledge", &m).unwrap(),
        "confidence: low [disputed] \u{b7} updated: 2026-11-07"
    );
    assert_eq!(
        key_facts("literature", &meta("year: 2017\nkind: paper\n")).unwrap(),
        "year: 2017 \u{b7} kind: paper"
    );
    assert_eq!(key_facts("knowledge", &meta("other: 1\n")), None);
    assert_eq!(key_facts("topics", &m), None);
}

#[test]
fn a_note_block_prints_header_facts_and_the_chosen_view() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("n.md");
    std::fs::write(
        &path,
        "---\nconfidence: low\nsuperseded_by: new\npart_of: abc\n---\n# T\n## Claim\nc\n## Evidence\ne\n",
    )
    .unwrap();
    let (block, ok) = note_block(&path, "knowledge/x/n.md", &Mode::default());
    assert!(ok);
    assert_eq!(
        block,
        "== knowledge/x/n.md\nsuperseded by: new\nconfidence: low\npart of: s:abc (extended version: mem show s:abc)\n# T\n## Claim\nc\n## Evidence\ne"
    );
    let mode = Mode {
        sections: vec!["conclusion".into()],
        ..Mode::default()
    };
    let (block, _) = note_block(&path, "knowledge/x/n.md", &mode);
    assert!(block.ends_with("## Claim\nc"), "{block}");
    let mode = Mode {
        outline: true,
        ..Mode::default()
    };
    let (block, _) = note_block(&path, "knowledge/x/n.md", &mode);
    assert!(
        block.ends_with("6: # T\n7: ## Claim\n9: ## Evidence"),
        "{block}"
    );
}

#[test]
fn a_note_without_frontmatter_shows_its_whole_text_and_an_unreadable_one_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("p.md");
    std::fs::write(&plain, "no block\n").unwrap();
    assert_eq!(
        note_block(&plain, "knowledge/x/p.md", &Mode::default()),
        ("== knowledge/x/p.md\nno block".to_owned(), true)
    );
    let bad = dir.path().join("b.md");
    std::fs::write(&bad, [0xff]).unwrap();
    assert_eq!(
        note_block(&bad, "knowledge/x/b.md", &Mode::default()),
        (
            "== knowledge/x/b.md\n(file is not valid UTF-8)".to_owned(),
            false
        )
    );
}
