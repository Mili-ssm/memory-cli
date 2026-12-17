use super::{
    DIVERGED_NAME, Git, MIN_STEP, PENDING_NAME, PUSH_LOCK_NAME, Routing, Start, clamp, driver_line,
    failure_word, projects_routing, push_listed, start, usable,
};
use crate::config::Env;
use crate::store_history::git_run::{Fault, Output};
use std::cell::RefCell;
use std::path::Path;
use std::time::{Duration, Instant};

#[test]
fn a_failure_is_one_word_in_the_order_python_tries_them() {
    for (stderr, word) in [
        (" ! [rejected] main -> main (fetch first)", "rejected"),
        ("remote: Permission denied", "auth"),
        (
            "fatal: unable to access 'https://x/': Could not resolve host",
            "network",
        ),
        ("fatal: Could not read from remote repository.", "network"),
        (" ! [remote rejected] main -> main (hook declined)", "other"),
        ("", "other"),
        // the earlier row wins
        ("[rejected] and permission denied", "rejected"),
    ] {
        assert_eq!(failure_word(stderr), word, "{stderr}");
    }
}

#[test]
fn an_upstream_is_a_remote_that_is_not_here_and_a_branch() {
    assert!(usable("origin", "refs/heads/main"));
    for (remote, reference) in [
        ("", "refs/heads/main"),
        (".", "refs/heads/main"),
        ("origin", "refs/tags/v1"),
        ("origin", ""),
    ] {
        assert!(!usable(remote, reference), "{remote} {reference}");
    }
}

#[test]
fn a_step_gets_the_time_left_and_none_under_the_minimum() {
    let ten = Duration::from_secs(10);
    assert_eq!(clamp(ten, Duration::from_secs(25)), Some(ten));
    assert_eq!(
        clamp(ten, Duration::from_secs(4)),
        Some(Duration::from_secs(4))
    );
    assert_eq!(clamp(ten, MIN_STEP), Some(MIN_STEP));
    assert_eq!(clamp(ten, Duration::from_millis(1999)), None);
}

fn listed(store: &Path, config: &Path, lines: &str) -> Env {
    std::fs::create_dir_all(config.join("agent-memory")).unwrap();
    std::fs::write(config.join("agent-memory").join("push"), lines).unwrap();
    Env::from_pairs([
        ("XDG_CONFIG_HOME", config.to_str().unwrap()),
        ("HOME", store.to_str().unwrap()),
    ])
}

#[test]
fn a_store_is_listed_by_a_stripped_line_equal_to_its_resolved_path() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    std::fs::create_dir(&store).unwrap();
    let here = crate::files::resolve(&store);
    let config = dir.path().join("config");
    let env = listed(&store, &config, &format!("/else\n  {}  \n", here.display()));
    assert!(push_listed(&store, &env));
    let other = listed(&store, &config, "/else\n\n~/store\nstore\n");
    assert!(!push_listed(&store, &other));
    let sandbox = Env::from_pairs([
        ("XDG_CONFIG_HOME", config.to_str().unwrap()),
        ("MEM_SANDBOX", "1"),
    ]);
    std::fs::write(
        config.join("agent-memory").join("push"),
        format!("{}\n", here.display()),
    )
    .unwrap();
    assert!(!push_listed(&store, &sandbox));
    assert!(push_listed(
        &store,
        &listed(&store, &config, &format!("{}\n", here.display()))
    ));
}

/// Answers each git call from a script of (argument prefix, answer); records the calls.
struct Script {
    answers: Vec<(&'static str, Output)>,
    calls: RefCell<Vec<String>>,
}

fn done(code: i32, out: &str, err: &str) -> Output {
    Output {
        code,
        stdout: out.as_bytes().to_vec(),
        stderr: err.as_bytes().to_vec(),
    }
}

impl Script {
    fn answer(&self, args: &[String]) -> Output {
        let line = args.join(" ");
        self.calls.borrow_mut().push(line.clone());
        self.answers
            .iter()
            .find(|(prefix, _)| line.starts_with(prefix))
            .map_or_else(|| done(1, "", "unscripted"), |(_, out)| out.clone())
    }

    fn pushed(&self) -> bool {
        self.calls
            .borrow()
            .iter()
            .any(|call| call.starts_with("push "))
    }
}

impl Git for Script {
    fn call(&self, args: &[String], _: Duration) -> Result<Output, Fault> {
        Ok(self.answer(args))
    }

    fn grouped(&self, args: &[String], _: Duration) -> Option<Output> {
        Some(self.answer(args))
    }
}

/// A store folder with a git dir, an equipped merge driver and the push file naming it.
fn world() -> (tempfile::TempDir, std::path::PathBuf, Env) {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    std::fs::create_dir_all(store.join(".git").join("info")).unwrap();
    std::fs::write(
        store.join(".git").join("info").join("attributes"),
        "memories/*.md merge=mem-memory\nprojects/*/*.md merge=mem-memory\n",
    )
    .unwrap();
    let here = crate::files::resolve(&store);
    let env = listed(
        &store,
        &dir.path().join("config"),
        &format!("{}\n", here.display()),
    );
    (dir, store, env)
}

fn script(ahead: &str, behind: &str) -> Script {
    let upstream = vec![
        ("ls-files -u", done(0, "", "")),
        ("symbolic-ref", done(0, "main\n", "")),
        ("config --get branch.main.remote", done(0, "origin\n", "")),
        (
            "config --get branch.main.merge",
            done(0, "refs/heads/main\n", ""),
        ),
        ("config merge.mem-memory", done(0, "", "")),
        ("rev-parse --verify", done(0, "abc\n", "")),
        ("rev-list --count @{u}..HEAD", done(0, ahead, "")),
        ("rev-list --count HEAD..@{u}", done(0, behind, "")),
        ("fetch", done(0, "", "")),
        ("push", done(0, "", "")),
    ];
    Script {
        answers: upstream,
        calls: RefCell::new(Vec::new()),
    }
}

fn ready<'a>(store: &Path, env: &Env, git: &'a Script) -> super::Sync<'a> {
    match start(store, env, git, Instant::now()) {
        Start::Ready(sync) => sync,
        Start::Skip => panic!("skipped"),
        Start::Handover(why) => panic!("handed over: {why}"),
    }
}

#[test]
fn a_store_that_is_not_listed_has_no_sync() {
    let (_dir, store, _) = world();
    let git = script("1\n", "0\n");
    assert!(matches!(
        start(
            &store,
            &Env::from_pairs([("HOME", "/nonexistent")]),
            &git,
            Instant::now()
        ),
        Start::Skip
    ));
    assert!(git.calls.borrow().is_empty());
}

#[test]
fn a_sync_ahead_of_its_upstream_fetches_before_and_pushes_after() {
    let (_dir, store, env) = world();
    let git = script("1\n", "0\n");
    let sync = ready(&store, &env, &git);
    assert!(!git.pushed());
    assert_eq!(sync.finish(), Some("pushed"));
    assert!(git.pushed());
    let calls = git.calls.borrow();
    let fetch = calls
        .iter()
        .position(|call| call.starts_with("fetch "))
        .unwrap();
    let push = calls
        .iter()
        .position(|call| call.starts_with("push "))
        .unwrap();
    assert!(fetch < push);
    assert!(calls[push].ends_with("-- origin HEAD:refs/heads/main"));
}

#[test]
fn a_sync_in_step_pushes_nothing_and_leaves_no_marker() {
    let (_dir, store, env) = world();
    std::fs::write(store.join(".git").join(PENDING_NAME), "").unwrap();
    let git = script("0\n", "0\n");
    assert_eq!(ready(&store, &env, &git).finish(), None);
    assert!(!git.pushed());
    assert!(!store.join(".git").join(PENDING_NAME).exists());
}

#[test]
fn an_upstream_with_new_commits_is_not_handed_over_and_nothing_is_written_before_the_commit() {
    let (_dir, store, env) = world();
    let git = script("1\n", "2\n");
    let _ = ready(&store, &env, &git);
    assert!(!store.join(".git").join(PUSH_LOCK_NAME).exists());
    assert!(!store.join(".git").join(PENDING_NAME).exists());
    assert!(
        !git.calls
            .borrow()
            .iter()
            .any(|call| call.starts_with("config merge"))
    );
}

#[test]
fn a_store_in_a_merge_is_handed_over() {
    let (_dir, store, env) = world();
    std::fs::write(store.join(".git").join("MERGE_HEAD"), "x").unwrap();
    assert!(matches!(
        start(&store, &env, &script("1\n", "0\n"), Instant::now()),
        Start::Handover(_)
    ));
}

#[test]
fn every_sync_registers_the_merge_driver_naming_this_binary() {
    let (_dir, store, env) = world();
    std::fs::remove_file(store.join(".git").join("info").join("attributes")).unwrap();
    let git = script("1\n", "0\n");
    assert_eq!(ready(&store, &env, &git).finish(), Some("pushed"));
    let calls = git.calls.borrow();
    assert!(calls.contains(&"config merge.mem-memory.name mem memory file merge".to_owned()));
    let driver = calls
        .iter()
        .find(|call| call.starts_with("config merge.mem-memory.driver "))
        .expect("the driver is registered");
    assert!(
        driver.ends_with(" history merge-file %O %A %B %P"),
        "{driver}"
    );
    let attributes =
        std::fs::read_to_string(store.join(".git").join("info").join("attributes")).unwrap();
    assert_eq!(
        attributes,
        "memories/*.md merge=mem-memory\nprojects/*/*.md merge=mem-memory\n"
    );
}

#[test]
fn the_driver_line_quotes_the_program_and_doubles_its_percent_signs() {
    assert_eq!(
        driver_line("/opt/mem"),
        "/opt/mem history merge-file %O %A %B %P"
    );
    assert_eq!(
        driver_line("/my dir/100%/mem"),
        "'/my dir/100%%/mem' history merge-file %O %A %B %P"
    );
}

#[test]
fn an_upstream_that_cannot_be_merged_is_diverged_and_leaves_the_marker() {
    let (_dir, store, env) = world();
    let mut git = script("1\n", "2\n");
    git.answers.insert(0, ("merge-tree", done(1, "", "")));
    assert_eq!(ready(&store, &env, &git).finish(), Some("diverged"));
    assert!(store.join(".git").join(DIVERGED_NAME).exists());
    assert!(store.join(".git").join(PENDING_NAME).exists());
    assert!(!git.pushed());
}

#[test]
fn a_commit_tree_answer_that_is_no_commit_id_is_the_failure_word() {
    let (_dir, store, env) = world();
    let mut git = script("1\n", "2\n");
    git.answers
        .insert(0, ("commit-tree", done(0, "not-an-id\n", "")));
    git.answers.insert(0, ("merge-tree", done(0, "tree\n", "")));
    assert_eq!(ready(&store, &env, &git).finish(), Some("not-an-id"));
    assert!(!git.pushed());
}

#[test]
fn a_fetch_that_fails_is_a_word_and_leaves_the_pending_marker() {
    let (_dir, store, env) = world();
    let mut git = script("1\n", "0\n");
    git.answers.insert(
        0,
        (
            "fetch",
            done(128, "", "fatal: Could not read from remote repository."),
        ),
    );
    assert_eq!(ready(&store, &env, &git).finish(), Some("network"));
    assert!(!git.pushed());
    assert!(store.join(".git").join(PENDING_NAME).exists());
}

#[test]
fn no_upstream_is_a_word_and_leaves_the_pending_marker_without_touching_the_network() {
    let (_dir, store, env) = world();
    let mut git = script("1\n", "0\n");
    git.answers
        .insert(0, ("config --get branch.main.merge", done(1, "", "")));
    assert_eq!(ready(&store, &env, &git).finish(), Some("no-upstream"));
    assert!(
        git.calls
            .borrow()
            .iter()
            .all(|call| !call.starts_with("fetch ") && !call.starts_with("push "))
    );
    assert!(store.join(".git").join(PENDING_NAME).exists());
}

#[test]
fn a_push_that_fails_is_a_word_and_keeps_the_marker() {
    let (_dir, store, env) = world();
    let mut git = script("1\n", "0\n");
    git.answers.insert(
        0,
        (
            "push",
            done(1, "", " ! [rejected] main -> main (fetch first)"),
        ),
    );
    assert_eq!(ready(&store, &env, &git).finish(), Some("rejected"));
    assert!(store.join(".git").join(PENDING_NAME).exists());
}

#[test]
fn a_clone_routes_projects_only_when_its_attributes_say_so() {
    let store = tempfile::tempdir().unwrap();
    assert_eq!(projects_routing(store.path()), Routing::NotARepo);
    let info = store.path().join(".git").join("info");
    std::fs::create_dir_all(&info).unwrap();
    assert_eq!(projects_routing(store.path()), Routing::Missing);
    let attributes = info.join("attributes");
    for (bytes, routing) in [
        (&b"memories/*.md merge=mem-memory\n"[..], Routing::Missing),
        (
            b"*.md text\r\nprojects/*/*.md merge=mem-memory\r\n",
            Routing::Covered,
        ),
        (b"\xff\n", Routing::Unreadable),
    ] {
        std::fs::write(&attributes, bytes).unwrap();
        assert_eq!(projects_routing(store.path()), routing);
    }
}
