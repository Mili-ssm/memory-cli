use super::{Row, topic_tree};
use crate::notes::Stop;
use std::path::Path;

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn store(topics: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "topics.yaml", topics);
    write(
        dir.path(),
        "knowledge/a/one.md",
        "---\nclaim: One\ntopics: [c, c, nope, 3]\nconfidence: high\n---\nx\n",
    );
    write(
        dir.path(),
        "knowledge/a/two.md",
        "---\nclaim: Two\ntopics: [b, d]\nconfidence: high\n---\nx\n",
    );
    write(dir.path(), "knowledge/a/bad.md", "no frontmatter\n");
    dir
}

fn lines(root: &Path, topic: Option<&str>) -> Vec<String> {
    topic_tree(root, topic)
        .unwrap()
        .rows
        .into_iter()
        .map(|Row { depth, id, notes }| format!("{}{id} {notes}", "  ".repeat(depth)))
        .collect()
}

#[test]
fn rows_nest_by_parent_in_code_point_order_with_counts_that_include_descendants() {
    let dir = store("z: {}\na: {}\nd: {parent: a}\nc: {parent: b}\nb: {parent: a}\n");
    assert_eq!(
        lines(dir.path(), None),
        ["a 2", "  b 2", "    c 1", "  d 1", "z 0"]
    );
}

#[test]
fn an_id_limits_the_tree_to_its_subtree_and_an_empty_one_is_none() {
    let dir = store("a: {}\nb: {parent: a}\nc: {parent: b}\n");
    assert_eq!(lines(dir.path(), Some("b")), ["b 2", "  c 1"]);
    assert_eq!(lines(dir.path(), Some("c")), ["c 1"]);
    assert_eq!(lines(dir.path(), Some("")), lines(dir.path(), None));
}

#[test]
fn an_unknown_id_and_a_note_that_cannot_be_read_follow_python() {
    let dir = store("a: {}\nb: {parent: a}\n");
    let Err(Stop::Message(message)) = topic_tree(dir.path(), Some("a-x")) else {
        panic!("unknown topic");
    };
    assert!(
        message.starts_with("unknown topic a-x: close ids: a; "),
        "{message}"
    );
    assert_eq!(
        topic_tree(dir.path(), None).unwrap().warnings.len(),
        1,
        "the note without frontmatter is skipped with a warning"
    );
    assert!(matches!(
        topic_tree(dir.path(), Some("é")),
        Err(Stop::Unsupported)
    ));
}

#[test]
fn a_cycle_or_a_self_parent_is_listed_once_or_not_at_all() {
    let dir = store("a: {}\nb: {parent: b}\nx: {parent: y}\ny: {parent: x}\n");
    assert_eq!(lines(dir.path(), None), ["a 0"]);
    assert_eq!(lines(dir.path(), Some("b")), ["b 1"]);
}
