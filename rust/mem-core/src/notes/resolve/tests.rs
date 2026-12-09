use super::{Resolved, posix, resolve_note};
use std::path::Path;

fn store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for rel in [
        "knowledge/x/alpha-one.md",
        "knowledge/x/alpha-two.md",
        "knowledge/y/beta.md",
        "research/2026-a-study/README.md",
    ] {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "---\n---\n").unwrap();
    }
    dir
}

fn rel(found: &Resolved) -> String {
    match found {
        Resolved::One(_, rel) => rel.clone(),
        Resolved::Many(rels) => rels.join(","),
        Resolved::None => "none".into(),
    }
}

#[test]
fn a_path_inside_the_root_wins_and_one_outside_does_not() {
    let dir = store();
    let root = dir.path();
    assert_eq!(
        rel(&resolve_note(root, "knowledge/y/beta.md", true)),
        "knowledge/y/beta.md"
    );
    let absolute = root.join("knowledge/y/beta.md");
    assert_eq!(
        rel(&resolve_note(root, absolute.to_str().unwrap(), true)),
        "knowledge/y/beta.md"
    );
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("beta.md"), "x").unwrap();
    assert_eq!(
        rel(&resolve_note(
            root,
            outside.path().join("beta.md").to_str().unwrap(),
            true
        )),
        "none"
    );
}

#[test]
fn a_handle_with_or_without_md_names_the_note_and_a_research_handle_is_its_folder() {
    let dir = store();
    assert_eq!(
        rel(&resolve_note(dir.path(), "beta", true)),
        "knowledge/y/beta.md"
    );
    assert_eq!(
        rel(&resolve_note(dir.path(), "beta.md", true)),
        "knowledge/y/beta.md"
    );
    assert_eq!(
        rel(&resolve_note(dir.path(), "2026-a-study", true)),
        "research/2026-a-study/README.md"
    );
}

#[test]
fn a_unique_prefix_names_the_note_and_a_shared_one_lists_every_match_sorted() {
    let dir = store();
    assert_eq!(
        rel(&resolve_note(dir.path(), "be", true)),
        "knowledge/y/beta.md"
    );
    assert_eq!(
        rel(&resolve_note(dir.path(), "alpha", true)),
        "knowledge/x/alpha-one.md,knowledge/x/alpha-two.md"
    );
    assert_eq!(
        rel(&resolve_note(dir.path(), "knowledge/y/be", true)),
        "knowledge/y/beta.md"
    );
}

#[test]
fn an_exact_handle_beats_prefixes_and_md_or_no_prefix_switches_them_off() {
    let dir = store();
    let extra = dir.path().join("knowledge/x/alpha.md");
    std::fs::write(extra, "---\n---\n").unwrap();
    assert_eq!(
        rel(&resolve_note(dir.path(), "alpha", true)),
        "knowledge/x/alpha.md"
    );
    assert_eq!(rel(&resolve_note(dir.path(), "alpha-o.md", true)), "none");
    assert_eq!(rel(&resolve_note(dir.path(), "alpha-o", false)), "none");
    assert_eq!(
        rel(&resolve_note(Path::new("/does/not/exist"), "alpha", true)),
        "none"
    );
    assert_eq!(rel(&resolve_note(dir.path(), ".md", true)), "none");
}

#[test]
fn a_relative_path_is_compared_as_python_does_with_slashes_on_every_platform() {
    let nested = Path::new("knowledge").join("cache").join("lru.md");
    assert_eq!(posix(&nested), "knowledge/cache/lru.md");
}
