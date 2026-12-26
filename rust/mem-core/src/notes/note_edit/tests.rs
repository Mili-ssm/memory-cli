use super::{commit, prepare, snapshot};
use crate::config::Env;
use crate::files;
use crate::memories::Outcome;
use crate::notes::test_support::{files_below, write_store};
use crate::notes::{EditRequest as Request, edit_note as run};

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

#[test]
fn a_note_edit_parses_each_note_once_before_the_write_and_once_after() {
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path();
    let note = |claim: &str| format!("---\nclaim: {claim}\ntopics: [a]\n---\n\nbody\n");
    let (first, second, third) = (note("x"), note("y"), note("z"));
    write_store(
        root,
        &[
            ("knowledge/a/n.md", first.as_str()),
            ("knowledge/a/o.md", second.as_str()),
            ("knowledge/a/p.md", third.as_str()),
        ],
    );
    crate::notes::apply_index(root).expect("index");
    let before = files::parsed::below(root);
    let config = tempfile::tempdir().expect("config");
    let env = Env::from_pairs([
        ("MEM_USAGE_LOG", "0"),
        ("XDG_CONFIG_HOME", config.path().to_str().expect("UTF-8")),
    ]);

    let answer = run(&Request {
        env: &env,
        store: Some(root),
        cwd: None,
        note: "n",
        section: None,
        claim: Some("changed"),
        topics: None,
        shrink: false,
        approved: false,
        today: "2026-12-06",
        new_group: &|| Some("g".to_owned()),
        stdin: &|| None,
    });

    assert!(
        matches!(answer, Outcome::Done { code: 0, .. }),
        "{answer:?}"
    );
    // the note itself is read once more, to be shown as the call names it
    assert_eq!(files::parsed::below(root) - before, 7);
}
