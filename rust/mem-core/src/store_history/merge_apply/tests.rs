use super::{Change, Ctx, INTERRUPTED_TEXT, MERGING_NAME, Merge, Stop};
use crate::store_history::git_run::Output;
use crate::store_history::git_run::tests::{Script, failed, ok};
use std::fs;

const OLD: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";

struct World {
    _dir: tempfile::TempDir,
    store: std::path::PathBuf,
    state: std::path::PathBuf,
}

fn world(marker: Option<&str>) -> World {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let store = dir.path().join("store");
    let state = dir.path().join("state");
    fs::create_dir_all(store.join(".git")).unwrap();
    fs::create_dir_all(&state).unwrap();
    if let Some(text) = marker {
        fs::write(store.join(".git").join(MERGING_NAME), text).unwrap();
    }
    World {
        _dir: dir,
        store,
        state,
    }
}

fn marker_exists(world: &World) -> bool {
    world.store.join(".git").join(MERGING_NAME).exists()
}

fn merge() -> Merge {
    Merge {
        old: OLD.to_owned(),
        new: NEW.to_owned(),
    }
}

fn recover(world: &World, git: &Script) -> Result<(), Stop> {
    Ctx {
        runner: git,
        store: &world.store,
        state: Some(&world.state),
    }
    .finish_interrupted()
}

#[test]
fn no_marker_means_no_git_call() {
    let world = world(None);
    let git = Script::new(|_| ok(""));
    assert_eq!(recover(&world, &git), Ok(()));
    assert_eq!(git.lines().len(), 0);
}

#[test]
fn a_marker_that_cannot_be_read_is_dropped_without_git() {
    let world = world(Some("only-one-word\n"));
    let git = Script::new(|_| ok(""));
    assert_eq!(recover(&world, &git), Ok(()));
    assert!(!marker_exists(&world));
    assert_eq!(git.lines().len(), 0);
}

#[test]
fn a_marker_whose_old_head_is_not_head_any_more_is_dropped() {
    let world = world(Some(&format!("{OLD} {NEW}\n")));
    let git = Script::new(|_| ok("3333333333333333333333333333333333333333\n"));
    assert_eq!(recover(&world, &git), Ok(()));
    assert!(!marker_exists(&world));
    assert_eq!(git.lines(), ["rev-parse --verify HEAD"]);
}

fn answers(read_tree: i32, update_ref: i32) -> Script {
    Script::new(move |args| match args.join(" ").as_str() {
        line if line.starts_with("rev-parse") => ok(&format!("{OLD}\n")),
        line if line.starts_with("diff-index") => failed(1, ""),
        line if line.starts_with("cat-file -e") => failed(128, "fatal: Not a valid object name"),
        line if line.starts_with("read-tree -m -u") => Output {
            code: read_tree,
            ..ok("")
        },
        line if line.starts_with("update-ref") => Output {
            code: update_ref,
            ..ok("")
        },
        _ => ok(""),
    })
}

#[test]
fn an_interrupted_merge_gets_its_read_tree_and_update_ref_again() {
    let world = world(Some(&format!("{OLD} {NEW}\n")));
    let git = answers(0, 0);
    assert_eq!(recover(&world, &git), Ok(()));
    assert!(!marker_exists(&world));
    let lines = git.lines();
    let tail = &lines[lines.len() - 2..];
    assert_eq!(
        tail,
        [
            format!("read-tree -m -u {OLD} {NEW}"),
            format!("update-ref HEAD {NEW} {OLD}")
        ]
    );
}

#[test]
fn a_read_tree_that_fails_is_rolled_back_and_the_marker_goes() {
    let world = world(Some(&format!("{OLD} {NEW}\n")));
    let git = answers(1, 0);
    assert_eq!(recover(&world, &git), Ok(()));
    assert!(!marker_exists(&world));
    assert!(git.lines().contains(&format!("read-tree {OLD}")));
    assert!(
        !git.lines()
            .iter()
            .any(|line| line.starts_with("update-ref"))
    );
}

#[test]
fn an_update_ref_that_fails_leaves_the_marker_and_says_the_merge_was_interrupted() {
    let world = world(Some(&format!("{OLD} {NEW}\n")));
    let git = answers(0, 1);
    assert_eq!(
        recover(&world, &git),
        Err(Stop::Git(INTERRUPTED_TEXT.to_owned()))
    );
    assert!(marker_exists(&world));
}

#[test]
fn applying_writes_the_marker_first_and_refusing_rolls_back() {
    let world = world(None);
    let git = answers(1, 0);
    let ctx = Ctx {
        runner: &git,
        store: &world.store,
        state: Some(&world.state),
    };
    assert_eq!(ctx.apply(&merge()), Ok(false));
    assert!(!marker_exists(&world));
    let done = answers(0, 0);
    let ctx = Ctx {
        runner: &done,
        store: &world.store,
        state: Some(&world.state),
    };
    assert_eq!(ctx.apply(&merge()), Ok(true));
    assert!(!marker_exists(&world));
}

fn undo(world: &World, work_blob: &str) -> (Script, String) {
    fs::write(world.store.join("memories.md"), "writer's text").unwrap();
    let work_blob = work_blob.to_owned();
    let git = Script::new(move |args| match args.first().map(String::as_str) {
        Some("hash-object") => ok(&format!("{work_blob}\n")),
        Some("cat-file") => ok("old text"),
        _ => ok(""),
    });
    let ctx = Ctx {
        runner: &git,
        store: &world.store,
        state: Some(&world.state),
    };
    let change = Change {
        path: "memories.md".to_owned(),
        old: Some("aaaa".to_owned()),
        new: Some("bbbb".to_owned()),
    };
    assert_eq!(ctx.undo_write(&change), Ok(()));
    let after = fs::read_to_string(world.store.join("memories.md")).unwrap();
    (git, after)
}

#[test]
fn a_file_a_writer_changed_since_the_merge_wrote_it_is_not_undone() {
    let world = world(None);
    let (git, after) = undo(&world, "cccc");
    assert_eq!(after, "writer's text");
    assert!(!git.lines().iter().any(|line| line.starts_with("cat-file")));
}

#[test]
fn a_file_the_merge_wrote_is_put_back_to_the_old_blob() {
    let world = world(None);
    let (_, after) = undo(&world, "bbbb");
    assert_eq!(after, "old text");
}
