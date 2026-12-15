use super::{
    HELD_NAME, IN_PROGRESS_TEXT, Report, Request, commit_if_changed, manual_message, oversized,
};
use crate::store_history::git_run::Output;
use crate::store_history::git_run::tests::{Script, failed, ok};
use std::fs;
use std::path::Path;
use std::time::Duration;

fn store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temporary folder");
    fs::create_dir(dir.path().join(".git")).expect("a .git folder");
    dir
}

fn run(git: &Script, store: &Path, bad: &[String], wait: Duration) -> Report {
    run_with(git, store, &|| Some(bad.to_vec()), wait)
}

fn run_with(
    git: &Script,
    store: &Path,
    validate: &dyn Fn() -> Option<Vec<String>>,
    wait: Duration,
) -> Report {
    let message = |count: usize| format!("{count} files");
    commit_if_changed(
        git,
        &Request {
            store,
            message: &message,
            validate: Some(validate),
            lock_wait: wait,
            now: 0.0,
            state: None,
        },
    )
}

/// A git that has `staged` staged, answers `changed` to the working-tree diff and `code` to `diff --cached --quiet`.
fn repo(staged: &'static str, changed: &'static str, code: i32) -> Script {
    Script::new(move |args| match args.join(" ").as_str() {
        line if line.starts_with("diff --cached --name-only -z") => ok(staged),
        line if line.starts_with("diff --name-only -z") => ok(changed),
        "diff --cached --quiet" => Output { code, ..ok("") },
        "diff --cached --name-only" => ok("a.md\n"),
        "rev-parse --short HEAD" => ok("abc1234\n"),
        _ => ok(""),
    })
}

#[test]
fn nothing_staged_commits_nothing_and_drops_the_held_list() {
    let dir = store();
    fs::write(dir.path().join(".git").join(HELD_NAME), "old.md\n").unwrap();
    let git = repo("", "", 0);
    let report = run(&git, dir.path(), &[], Duration::ZERO);
    assert_eq!(report, Report::default());
    assert_eq!(
        git.lines(),
        [
            "ls-files -u",
            "add -A -- .",
            "diff --cached --name-only -z --diff-filter=d",
            "diff --cached --quiet",
        ]
    );
    assert!(!dir.path().join(".git").join(HELD_NAME).exists());
}

#[test]
fn a_failing_file_is_unstaged_and_listed_and_the_rest_is_committed() {
    let dir = store();
    let git = repo("a.md\0b.md\0", "", 1);
    let report = run(&git, dir.path(), &["b.md".to_owned()], Duration::ZERO);
    assert_eq!(report.commit.as_deref(), Some("abc1234"));
    assert_eq!(report.held, ["b.md"]);
    assert_eq!(report.error, None);
    assert_eq!(
        git.lines(),
        [
            "ls-files -u",
            "add -A -- .",
            "diff --cached --name-only -z --diff-filter=d",
            "diff --name-only -z -- a.md b.md",
            "diff --cached -M --name-status -z",
            "reset -q -- b.md",
            "diff --cached --quiet",
            "diff --cached --name-only",
            "commit -q -m 1 files",
            "rev-parse --short HEAD",
        ]
    );
    let held = fs::read_to_string(dir.path().join(".git").join(HELD_NAME)).unwrap();
    assert_eq!(held, "b.md\n");
}

#[test]
fn a_file_a_writer_changed_meanwhile_is_held_silently() {
    let dir = store();
    let git = repo("a.md\0", "a.md\0", 1);
    let report = run(&git, dir.path(), &[], Duration::ZERO);
    assert_eq!(report.held, Vec::<String>::new());
    assert!(git.lines().contains(&"reset -q -- a.md".to_owned()));
    // the list names what failed the validator, not what a writer changed meanwhile
    assert!(!dir.path().join(".git").join(HELD_NAME).exists());
}

#[test]
fn the_validator_runs_after_the_staging_and_before_the_unstaging() {
    let dir = store();
    let git = repo("a.md\0b.md\0", "", 1);
    let seen = std::cell::RefCell::new(Vec::new());
    let validate = || {
        *seen.borrow_mut() = git.lines();
        Some(vec!["b.md".to_owned()])
    };
    let report = run_with(&git, dir.path(), &validate, Duration::ZERO);
    assert_eq!(report.held, ["b.md"]);
    assert_eq!(
        *seen.borrow(),
        [
            "ls-files -u",
            "add -A -- .",
            "diff --cached --name-only -z --diff-filter=d"
        ]
    );
}

#[test]
fn nothing_staged_never_asks_the_validator() {
    let dir = store();
    let git = repo("", "", 0);
    let validate = || -> Option<Vec<String>> { panic!("the validator ran with nothing staged") };
    assert_eq!(
        run_with(&git, dir.path(), &validate, Duration::ZERO),
        Report::default()
    );
}

#[test]
fn a_store_that_became_unjudgeable_commits_nothing() {
    let dir = store();
    let git = repo("a.md\0", "", 1);
    let report = run_with(&git, dir.path(), &|| None, Duration::ZERO);
    assert_eq!(report.error.as_deref(), Some(super::UNJUDGEABLE_TEXT));
    assert_eq!(report.commit, None);
    assert!(!git.lines().iter().any(|line| line.starts_with("commit")));
}

#[test]
fn unmerged_paths_stop_before_anything_is_staged() {
    let dir = store();
    let git = Script::new(|_| ok("100644 abc 1\tx.md\n"));
    let report = run(&git, dir.path(), &[], Duration::ZERO);
    assert_eq!(report.error.as_deref(), Some(IN_PROGRESS_TEXT));
    assert_eq!(git.lines(), ["ls-files -u"]);
}

#[test]
fn a_marker_of_a_stopped_merge_stops_without_a_git_call() {
    let dir = store();
    fs::write(dir.path().join(".git").join("MERGE_HEAD"), "x").unwrap();
    let git = repo("", "", 0);
    let report = run(&git, dir.path(), &[], Duration::ZERO);
    assert_eq!(report.error.as_deref(), Some(IN_PROGRESS_TEXT));
    assert_eq!(git.lines(), Vec::<String>::new());
}

#[test]
fn a_git_failure_is_the_error_and_stops_the_sequence() {
    let dir = store();
    let git = Script::new(|args| {
        if args[0] == "add" {
            failed(128, "fatal: unable to write index\n")
        } else {
            ok("")
        }
    });
    let report = run(&git, dir.path(), &[], Duration::ZERO);
    assert_eq!(
        report.error.as_deref(),
        Some("git add failed: fatal: unable to write index")
    );
    assert_eq!(git.lines(), ["ls-files -u", "add -A -- ."]);
}

#[test]
fn a_status_other_than_a_difference_is_a_diff_failure() {
    let dir = store();
    let git = repo("", "", 129);
    let report = run(&git, dir.path(), &[], Duration::ZERO);
    assert_eq!(report.error.as_deref(), Some("git diff failed: exit 129"));
}

#[test]
fn a_busy_lock_is_an_error_after_the_wait() {
    let dir = store();
    let path = dir.path().join(".git").join(super::LOCK_NAME);
    let holder = crate::platform::locks::open_lock(&path, 0o644).unwrap();
    crate::platform::locks::try_lock(&holder, false).unwrap();
    let git = repo("", "", 0);
    let report = run(&git, dir.path(), &[], Duration::ZERO);
    assert_eq!(
        report.error.as_deref(),
        Some("the commit lock stayed busy for 10 s")
    );
    assert_eq!(git.lines(), Vec::<String>::new());
}

#[test]
fn files_over_the_limit_are_found_outside_the_ignored_folders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let big = vec![0_u8; 5 * 1024 * 1024 + 1];
    for rel in [
        "keep/big.bin",
        "research/x/data/big.bin",
        "node_modules/big.bin",
        ".git/big.bin",
        "keep/.curation-log",
        "keep/.big.tmp",
    ] {
        fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
        fs::write(root.join(rel), &big).unwrap();
    }
    fs::write(root.join("small.md"), "x").unwrap();
    assert_eq!(oversized(root), Some(vec!["keep/big.bin".to_owned()]));
}

#[test]
fn the_manual_message_counts_its_files() {
    assert_eq!(
        manual_message("2026-12-07 10:30", 1),
        "manual commit 2026-12-07 10:30: 1 file"
    );
    assert_eq!(
        manual_message("2026-12-07 10:30", 0),
        "manual commit 2026-12-07 10:30: 0 files"
    );
}
