use super::{apply_index, with_index};
use crate::notes::Stop;
use std::path::Path;

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap()
}

#[test]
fn a_block_is_appended_with_the_separator_the_text_needs() {
    let block = "\nX\n";
    let tail = "<!-- hub:index:start -->\nX\n<!-- hub:index:end -->\n";
    assert_eq!(with_index("", block).unwrap(), tail);
    assert_eq!(
        with_index("# T\n", block).unwrap(),
        format!("# T\n\n{tail}")
    );
    assert_eq!(with_index("# T", block).unwrap(), format!("# T\n\n{tail}"));
    assert_eq!(
        with_index("# T\n\n", block).unwrap(),
        format!("# T\n\n{tail}")
    );
}

#[test]
fn the_block_between_the_markers_is_replaced_and_stray_markers_are_refused() {
    let old = "a\n<!-- hub:index:start -->\nold\n<!-- hub:index:end -->\nz\n";
    assert_eq!(
        with_index(old, "NEW").unwrap(),
        "a\n<!-- hub:index:start -->NEW<!-- hub:index:end -->\nz\n"
    );
    for bad in [
        "<!-- hub:index:start -->",
        "<!-- hub:index:end -->\n<!-- hub:index:start -->",
        "<!-- hub:index:start --><!-- hub:index:start --><!-- hub:index:end -->",
    ] {
        assert!(with_index(bad, "x").is_err(), "{bad}");
    }
}

fn store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "topics.yaml", "a: {}\nb: {parent: a}\nz: {}\n");
    for kind in ["literature", "knowledge", "research"] {
        write(root, &format!("{kind}/README.md"), "# T\n"); // a top-level README is never created
    }
    write(
        root,
        "literature/a/2020-p.md",
        "---\ntitle: 'A | B'\nyear: 2020\nkind: paper\nlevel: basic\ntopics: [b]\n---\nx\n",
    );
    write(
        root,
        "knowledge/a/c.md",
        "---\nclaim: Claim\nconfidence: high\nsuperseded_by: d\n---\nx\n",
    );
    write(root, "knowledge/a/bad.md", "no frontmatter\n");
    write(
        root,
        "research/r1/README.md",
        "---\ntitle: R\nstarted: 2026-01-02\nstatus: active\n---\nx\n",
    );
    dir
}

#[test]
fn the_indexes_are_written_once_and_a_second_run_changes_nothing() {
    let dir = store();
    let root = dir.path();
    let changed = apply_index(root).unwrap();
    assert_eq!(
        changed,
        [
            "literature/README.md",
            "literature/a/README.md",
            "knowledge/README.md",
            "knowledge/a/README.md",
            "research/README.md",
        ]
    );
    assert!(
        read(root, "literature/a/README.md")
            .contains("| 2020 | [A \\| B](2020-p.md) | paper | basic | b |")
    );
    assert!(read(root, "knowledge/a/README.md").contains("[Claim](c.md) (superseded)"));
    assert!(
        read(root, "research/README.md").contains("| 2026-01-02 | [R](r1/README.md) | active |  |")
    );
    assert!(read(root, "knowledge/a/README.md").contains("### general"));
    assert_eq!(apply_index(root).unwrap(), Vec::<String>::new());
}

#[test]
fn a_refused_readme_stops_everything_before_any_write() {
    let dir = store();
    let root = dir.path();
    write(root, "research/README.md", "<!-- hub:index:start -->\n");
    let Err(Stop::Message(message)) = apply_index(root) else {
        panic!("refused");
    };
    assert!(
        message.starts_with("research/README.md: index markers"),
        "{message}"
    );
    assert_eq!(read(root, "literature/README.md"), "# T\n");
    assert!(!root.join("literature/a/README.md").exists());
}

#[test]
fn a_missing_topics_file_is_pythons_message() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        apply_index(dir.path()),
        Err(Stop::Message("topics.yaml is missing".into()))
    );
}
