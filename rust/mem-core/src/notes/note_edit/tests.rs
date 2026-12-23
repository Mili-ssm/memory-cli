use super::{commit, prepare, snapshot};
use crate::memories::Outcome;
use crate::notes::test_support::{files_below, write_store};

/// The second write of the edit (the note, after the log) is made to fail by the index write that follows it: a
/// folder stands where a listing was, which also shows a file that cannot be put back being named.
#[test]
fn a_write_that_fails_after_the_note_puts_the_note_and_the_log_back() {
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path();
    let old = "---\nclaim: x\ntopics: [a]\n---\n\nbody\n";
    write_store(root, &[("knowledge/a/n.md", old)]);
    crate::notes::apply_index(root).expect("index");
    let path = root.join("knowledge/a/n.md");
    let snap = snapshot(root, &path, "knowledge/a/n.md").expect("note");
    let prepared = prepare(root, &snap, &|| Some("g".to_owned())).expect("prepared");
    let listing = prepared.listings[0].0.clone();
    std::fs::remove_file(&listing).expect("remove");
    std::fs::create_dir_all(listing.join("inside")).expect("folder");
    let before = files_below(root);

    let answer = commit(root, &snap, &old.replace("claim: x", "claim: y"), &prepared);

    let Err(Outcome::Done { stderr, code, .. }) = answer else {
        panic!("a native failure");
    };
    assert_eq!(code, 2);
    assert!(stderr.contains("README.md"), "{stderr}");
    assert_eq!(files_below(root), before);
}
