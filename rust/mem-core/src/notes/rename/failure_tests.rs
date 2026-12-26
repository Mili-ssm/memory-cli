use super::{Request, decide, write_and_report};
use crate::memories::Outcome;
use crate::notes::test_support::{files_below, write_store};
use std::path::Path;

fn note(body: &str) -> String {
    format!("---\nclaim: x\ntopics: [a]\n---\n\n{body}\n")
}

/// Two notes link to the note to rename, so the rename rewrites two files before it moves the note.
fn store(root: &Path) {
    let link = note("[t](old.md)");
    write_store(
        root,
        &[
            ("knowledge/a/old.md", &note("body")),
            ("knowledge/a/one.md", &link),
            ("knowledge/a/two.md", &link),
        ],
    );
}

#[test]
fn a_second_file_that_cannot_be_written_leaves_every_file_as_it_was() {
    let dir = tempfile::tempdir().expect("dir");
    store(dir.path());
    let group = || Some("g".to_owned());
    let Ok(plan) = decide(&Request {
        store: Some(dir.path()),
        note: "old",
        new_stem: "new",
        new_group: &group,
    }) else {
        panic!("a plan");
    };
    // a folder stands where the second file was
    let second = plan.edits[1].0.clone();
    std::fs::remove_file(&second).expect("remove");
    std::fs::create_dir_all(second.join("inside")).expect("folder");
    let before = files_below(dir.path());

    let Outcome::Done { stderr, code, .. } = write_and_report(&plan) else {
        panic!("an answer");
    };

    assert_eq!(code, 1);
    let name = second.file_name().unwrap().to_string_lossy().into_owned();
    assert!(stderr.contains(&name), "{stderr}");
    assert!(stderr.ends_with("; nothing was written\n"), "{stderr}");
    assert_eq!(files_below(dir.path()), before);
}
