use super::{handle_fields, link_edits};
use std::path::{Path, PathBuf};

/// A store with `knowledge/cache/old.md` and a folder of notes beside it; the resolved path of the note.
fn store() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("a temporary folder");
    // `files::resolve`, as the command does: `canonicalize` adds a `\\?\` prefix on Windows that no link resolves to
    let root = crate::files::resolve(dir.path());
    std::fs::create_dir_all(root.join("knowledge/cache")).expect("folders");
    std::fs::create_dir_all(root.join("knowledge/queue")).expect("folders");
    let old = root.join("knowledge/cache/old.md");
    std::fs::write(&old, "x").expect("the note");
    (dir, old)
}

fn edited(text: &str, base: &Path, old: &Path) -> (String, usize) {
    link_edits(text, base, old, "new.md", false).expect("judged")
}

#[test]
fn a_link_keeps_its_prefix_anchor_and_title() {
    let (dir, old) = store();
    let base = dir.path().join("knowledge/queue/q.md");
    let text = "[a](../cache/old.md) [b](../cache/old.md#claim) [c](../cache/old.md \"t\") [d](<../cache/old.md>)\n[ref]: ../cache/old.md\n";
    let (out, count) = edited(text, &base, &old);
    assert_eq!(count, 5);
    assert_eq!(
        out,
        "[a](../cache/new.md) [b](../cache/new.md#claim) [c](../cache/new.md \"t\") [d](<../cache/new.md>)\n[ref]: ../cache/new.md\n"
    );
}

#[test]
fn code_and_other_targets_are_left_alone() {
    let (dir, old) = store();
    let base = dir.path().join("knowledge/queue/q.md");
    let text = "```\n[f](../cache/old.md)\n```\n`[s](../cache/old.md)` [web](https://x/old.md) [m](mailto:old.md) [t](../cache/other.md) [anchor](#old.md)\n";
    assert_eq!(edited(text, &base, &old), (text.to_owned(), 0));
}

#[test]
fn a_percent_escape_and_a_dotted_path_name_the_same_file() {
    let (dir, old) = store();
    let base = dir.path().join("knowledge/queue/q.md");
    let (out, count) = edited(
        "[a](../cache/o%6Cd.md) [b](../queue/../cache/old.md)",
        &base,
        &old,
    );
    assert_eq!(count, 2);
    assert_eq!(out, "[a](../cache/new.md) [b](../queue/../cache/new.md)");
}

#[test]
fn a_masked_accent_keeps_the_offsets_of_the_line() {
    let (dir, old) = store();
    let base = dir.path().join("knowledge/queue/q.md");
    let (out, count) = edited("`é` ñ [á](../cache/old.md) é", &base, &old);
    assert_eq!((out.as_str(), count), ("`é` ñ [á](../cache/new.md) é", 1));
}

#[test]
fn the_handle_fields_that_name_the_note_name_the_new_one() {
    let text = "---\nsuperseded_by: old\ndistinct_from: [zed, old, alpha]\n---\n\nBody\n";
    let (out, count) = handle_fields(text, "old", "new").expect("judged");
    assert_eq!(count, 2);
    assert_eq!(
        out,
        "---\nsuperseded_by: new\ndistinct_from: [alpha, new, zed]\n---\n\nBody\n"
    );
}

#[test]
fn other_handles_and_text_without_frontmatter_stay() {
    let text = "---\nsuperseded_by: other\ndistinct_from: [zed, alpha]\n---\n\nold\n";
    assert_eq!(
        handle_fields(text, "old", "new").expect("judged"),
        (text.to_owned(), 0)
    );
    let plain = "no frontmatter\n";
    assert_eq!(
        handle_fields(plain, "old", "new").expect("judged"),
        (plain.to_owned(), 0)
    );
}

#[test]
fn a_list_python_cannot_sort_is_not_judged() {
    let text = "---\ndistinct_from: [3, old]\n---\n\nBody\n";
    assert!(handle_fields(text, "old", "new").is_err());
}

#[test]
fn on_windows_only_a_target_that_names_a_file_is_judged() {
    let (dir, old) = store();
    let base = dir.path().join("knowledge/queue/q.md");
    let web = "[web](https://x/old.md) [mail](mailto:a@b.c) [anchor](#a:b) [empty]()";
    assert_eq!(
        link_edits(web, &base, &old, "new.md", true).expect("judged"),
        (web.to_owned(), 0)
    );
    for odd in ["[a](x\\old.md)", "[b](..\\cache\\old.md)"] {
        assert!(
            link_edits(odd, &base, &old, "new.md", true).is_err(),
            "{odd}"
        );
    }
    let other = "[a](x\\other.md)";
    assert_eq!(
        link_edits(other, &base, &old, "new.md", true).expect("judged"),
        (other.to_owned(), 0)
    );
}
