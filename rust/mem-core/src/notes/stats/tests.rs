use super::{is_index_readme, orphans_in, summarize};
use crate::notes::Stop;
use std::path::Path;

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
    std::fs::write(path, text).expect("file");
}

const LITERATURE: &str = "---\ntitle: T\n---\nbody\n";

#[test]
fn generated_readmes_of_the_typed_folders_are_not_links() {
    for rel in [
        "literature/README.md",
        "research/README.md",
        "knowledge/ops/README.md",
    ] {
        assert!(is_index_readme(rel), "{rel}");
    }
    for rel in [
        "README.md",
        "docs/README.md",
        "research/x/README.md",
        "literature/ops/x.md",
    ] {
        assert!(!is_index_readme(rel), "{rel}");
    }
}

#[test]
fn a_note_is_an_orphan_until_a_file_other_than_an_index_links_to_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "literature/ai/a.md", LITERATURE);
    write(
        root,
        "literature/ai/b.md",
        "---\ntitle: B\n---\n[a](a.md) and [self](b.md)\n",
    );
    write(
        root,
        "knowledge/ops/c.md",
        "---\ntitle: C\n---\n[b](../../literature/ai/b.md)\n",
    );
    write(root, "literature/README.md", "[c](ai/a.md)\n");
    write(
        root,
        "notes.md",
        "[dir](knowledge/ops) `[x](knowledge/ops/c.md)`\n",
    );
    let found = orphans_in(root, &[]).expect("a readable store");
    assert_eq!(found, ["knowledge/ops/c.md"]);
    let scoped = orphans_in(root, &["literature".to_owned()]).expect("a scope");
    assert_eq!(scoped, Vec::<String>::new());
    assert_eq!(
        orphans_in(root, &["nowhere".to_owned()]),
        Err(Stop::Message(
            "no such file or folder in the hub: nowhere".to_owned()
        ))
    );
}

#[test]
fn the_counts_follow_python() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "literature/ai/a.md", LITERATURE);
    write(root, "literature/ml/b.md", LITERATURE);
    write(root, "knowledge/ops/c.md", "no frontmatter");
    let summary = summarize(root).expect("a readable store");
    assert_eq!(summary.kinds, [2, 1, 0]);
    let names: Vec<_> = summary
        .domains
        .iter()
        .map(|d| format!("{}/{}:{}", d.kind, d.name, d.notes))
        .collect();
    assert_eq!(
        names,
        ["literature/ai:1", "literature/ml:1", "knowledge/ops:1"]
    );
    assert_eq!(summary.topics, 0, "no topics.yaml counts none");
    assert_eq!(summary.syntheses, None);
    assert_eq!(summary.orphans, 3);
    assert_eq!(
        summary.chars,
        2 * LITERATURE.chars().count() + "no frontmatter".len()
    );
    write(
        root,
        "topics.yaml",
        "a: {description: x}\nb: {description: y}\n",
    );
    assert_eq!(summarize(root).expect("topics").topics, 2);
}
