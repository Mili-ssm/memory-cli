use super::{Held, NoteFields, Prepared, Section, discard, prepare, reason, write};
use crate::memories::Outcome;
use std::path::Path;

const TEXT: &str = "Hot paths dominate.\n\nSources: experience 2026-12-01\n";
const BODY: &str = "## Claim\n\nShort recall.\n\n## Evidence\n\nSee the part.\n\n## Applies when\n\nAlways.\n\n\
                    ## Does not apply when\n\nNever.\n";
const NOTE: &str = "knowledge/queue/hot-paths-dominate.md";

fn store(root: &Path) {
    std::fs::create_dir_all(root.join("templates")).unwrap();
    std::fs::create_dir_all(root.join("knowledge")).unwrap();
    for (name, text) in [
        (
            "knowledge",
            include_str!("../../../../../../memory_cli/templates/knowledge.md"),
        ),
        (
            "literature",
            include_str!("../../../../../../memory_cli/templates/literature.md"),
        ),
        (
            "research",
            include_str!("../../../../../../memory_cli/templates/research.md"),
        ),
    ] {
        std::fs::write(root.join(format!("templates/{name}.md")), text).unwrap();
    }
    std::fs::write(root.join("mem-store.yaml"), "{}\n").unwrap();
    std::fs::write(root.join("topics.yaml"), "queue: {}\n").unwrap();
}

fn prepared(root: &Path) -> Prepared {
    let fields = NoteFields {
        slug: "hot-paths-dominate",
        claim: "Hot paths dominate",
        confidence: "high",
        level: "basic",
        origin: "experience 2026-12-01",
    };
    let section = Section {
        part_of: "queues#hot-path".to_owned(),
        text: TEXT,
    };
    let topics = ["queue".to_owned()];
    match prepare((root, "2026-12-18"), &topics, (&fields, BODY), &section) {
        Ok(prepared) => prepared,
        Err(Held::Refused(message)) => panic!("refused: {message}"),
        Err(Held::Outcome(outcome)) => panic!("handed over: {outcome:?}"),
    }
}

#[test]
fn an_index_that_cannot_be_rendered_leaves_no_note_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    store(root);
    let prepared = prepared(root);
    // The index no longer renders once the note is the only thing written: a topic file Python refuses.
    std::fs::write(root.join("topics.yaml"), "queue: [\n").unwrap();
    let Err(Outcome::Done { stderr, code, .. }) = write(root, &prepared) else {
        panic!("a native failure was expected");
    };
    assert_eq!(code, 1);
    assert!(stderr.contains("nothing was written"), "{stderr}");
    assert!(
        !stderr.contains("created") && !stderr.contains("mem index"),
        "{stderr}"
    );
    assert!(!root.join(NOTE).exists());
    assert!(!root.join("knowledge/queue").exists());
}

#[test]
fn a_folder_another_process_filled_survives_the_discard() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    store(root);
    let prepared = prepared(root);
    std::fs::create_dir_all(root.join("knowledge/queue")).unwrap();
    std::fs::write(root.join(NOTE), "x").unwrap();
    std::fs::write(root.join("knowledge/queue/theirs.md"), "kept").unwrap();
    assert_eq!(discard(root, &prepared), Ok(()));
    assert!(!root.join(NOTE).exists());
    assert_eq!(
        std::fs::read_to_string(root.join("knowledge/queue/theirs.md")).unwrap(),
        "kept"
    );
}

#[cfg(unix)]
#[test]
fn a_note_that_cannot_be_removed_is_a_failure_that_names_it_not_a_hand_over() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    store(root);
    let prepared = prepared(root);
    let folder = root.join("knowledge/queue");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(root.join(NOTE), "x").unwrap();
    let original = std::fs::metadata(&folder).unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    std::fs::set_permissions(&folder, locked).unwrap();
    let removed = discard(root, &prepared);
    let binds = std::fs::write(folder.join("probe"), "").is_err();
    std::fs::set_permissions(&folder, original).unwrap();
    if !binds {
        return; // permissions do not bind this user (root): nothing to show
    }
    let left = removed.unwrap_err();
    assert!(left.contains("hot-paths-dominate.md"), "{left}");
    assert!(root.join(NOTE).exists());
}

#[test]
fn what_an_outcome_said_is_given_back_without_the_prefix() {
    let said = crate::memories::done(
        String::new(),
        "mem: the note has 1 problems\n".to_owned(),
        1,
    );
    assert_eq!(reason(&said), "the note has 1 problems");
    assert_eq!(reason(&Outcome::unported("a store")), "a store");
}

/// A listing the discard has to write sits in a folder closed for writing.
#[cfg(unix)]
#[test]
fn a_listing_that_cannot_be_written_back_is_named() {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    store(root);
    let prepared = prepared(root);
    // the listings name the note, so taking it away has them written again
    std::fs::create_dir_all(root.join(NOTE).parent().unwrap()).unwrap();
    let note = "---\nclaim: x\ntopics: [queue]\nconfidence: high\nlevel: basic\norigin: research\n\
                updated: '2026-12-01'\n---\n\n## Claim\n\nx\n";
    std::fs::write(root.join(NOTE), note).unwrap();
    let written = crate::notes::apply_index(root).expect("index");
    // the note is already gone, so the listing that still names it has to be written
    std::fs::remove_file(root.join(NOTE)).unwrap();
    let folder = root.join(&written[0]).parent().unwrap().to_owned();
    std::fs::set_permissions(&folder, Permissions::from_mode(0o500)).unwrap();
    // a process that may write anyway (root) cannot show the failure
    let closed = std::fs::write(folder.join("probe"), "").is_err();
    let result = discard(root, &prepared);
    std::fs::set_permissions(folder, Permissions::from_mode(0o700)).unwrap();
    if closed {
        let left = result.expect_err("the listing was not written");
        assert!(left.contains("README.md"), "{left}");
    }
}
