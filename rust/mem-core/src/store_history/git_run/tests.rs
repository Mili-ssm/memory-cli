use super::{Fault, GitError, Output, Runner, checked, commit, env_removals, timeout_text};
use std::cell::RefCell;
use std::ffi::OsString;

type Answer = Box<dyn Fn(&[String]) -> Output>;

/// A runner that answers each call from a script and records the calls.
pub(crate) struct Script {
    pub calls: RefCell<Vec<Vec<String>>>,
    answer: Answer,
    fault: Option<Fault>,
}

impl Script {
    pub(crate) fn new(answer: impl Fn(&[String]) -> Output + 'static) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            answer: Box::new(answer),
            fault: None,
        }
    }

    fn faulting(fault: Fault) -> Self {
        Self {
            fault: Some(fault),
            ..Self::new(|_| ok(""))
        }
    }

    pub(crate) fn lines(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .map(|call| call.join(" "))
            .collect()
    }
}

impl Runner for Script {
    fn run(&self, args: &[String]) -> Result<Output, Fault> {
        self.calls.borrow_mut().push(args.to_vec());
        self.fault
            .clone()
            .map_or_else(|| Ok((self.answer)(args)), Err)
    }
}

pub(crate) fn ok(stdout: &str) -> Output {
    Output {
        code: 0,
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
    }
}

pub(crate) fn failed(code: i32, stderr: &str) -> Output {
    Output {
        code,
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    }
}

fn names(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

#[test]
fn only_the_git_variables_that_redirect_a_repository_are_removed() {
    let all = names(&[
        "PATH",
        "GIT_DIR",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_CONFIG_COUNT",
        "git_work_tree",
        "Git_Config_Global",
    ]);
    assert_eq!(
        env_removals(false, &all),
        names(&["GIT_DIR", "GIT_CONFIG_COUNT"])
    );
    // on Windows the names are case-insensitive: Python upper-cases them
    assert_eq!(
        env_removals(true, &all),
        names(&["GIT_DIR", "GIT_CONFIG_COUNT", "git_work_tree"])
    );
}

#[test]
fn a_failed_call_reports_the_last_line_of_the_error_text() {
    let git = Script::new(|_| failed(128, "warning: x\nfatal: not a repository\n\n"));
    assert_eq!(
        checked(&git, &["status"]),
        Err(GitError(
            "git status failed: fatal: not a repository".to_owned()
        ))
    );
    let silent = Script::new(|_| failed(1, ""));
    assert_eq!(
        checked(&silent, &["status"]),
        Err(GitError("git status failed".to_owned()))
    );
}

#[test]
fn a_fault_is_named_after_the_subcommand() {
    let git = Script::faulting(Fault::Timeout(
        "Command '[]' timed out after 10 seconds".into(),
    ));
    assert_eq!(
        checked(&git, &["add", "-A"]),
        Err(GitError(
            "git add: Command '[]' timed out after 10 seconds".to_owned()
        ))
    );
}

#[test]
fn the_timeout_text_is_the_list_repr_of_the_command() {
    let argv = [
        "/usr/bin/git".to_owned(),
        "commit".to_owned(),
        "it's".to_owned(),
    ];
    assert_eq!(
        timeout_text(&argv),
        "Command '['/usr/bin/git', 'commit', \"it's\"]' timed out after 10 seconds"
    );
}

#[test]
fn a_commit_without_an_identity_is_retried_with_the_fallback_for_each_unset_key() {
    let git = Script::new(|args| {
        let line = args.join(" ");
        if line.starts_with("commit") {
            return failed(
                128,
                "Author identity unknown\n\nfatal: unable to auto-detect email address\n",
            );
        }
        if line == "config --get user.name" {
            return ok("someone\n");
        }
        if line.starts_with("config --get") {
            return failed(1, "");
        }
        ok("")
    });
    // the script answers the retry (it is not a plain `commit`) with success
    assert_eq!(commit(&git, "msg"), Ok(()));
    assert_eq!(
        git.lines(),
        [
            "commit -q -m msg",
            "config --get user.name",
            "config --get user.email",
            "-c user.email=mem@localhost commit -q -m msg",
        ]
    );
}

#[test]
fn any_other_commit_failure_is_not_retried() {
    let git = Script::new(|_| failed(1, "nothing added"));
    assert_eq!(
        commit(&git, "msg"),
        Err(GitError("git commit failed: nothing added".to_owned()))
    );
    assert_eq!(git.calls.borrow().len(), 1);
}

/// A "git" that exits at once but leaves a child holding its stdout: `Process::run` must give up at the deadline
/// with the timeout text, not wait for the child.
#[cfg(unix)]
#[test]
fn a_child_holding_the_pipe_open_after_git_exits_times_out() {
    use super::Process;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("git");
    std::fs::write(&program, "#!/bin/sh\nsleep 30 &\nexit 0\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let process = Process {
        program: program.display().to_string(),
        store: dir.path().to_path_buf(),
        removals: Vec::new(),
        timeout: std::time::Duration::from_millis(300),
        tree: false,
        bare: false,
    };
    let started = std::time::Instant::now();
    let fault = process.run(&["status".to_owned()]).unwrap_err();
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    let Fault::Timeout(text) = fault else {
        panic!("expected a timeout, got {fault:?}");
    };
    assert!(text.starts_with("Command '['"), "{text}");
    assert!(text.ends_with("' timed out after 10 seconds"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_tree_git_runs_in_the_tree_with_no_flags_and_literal_pathspecs() {
    use super::Process;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("git");
    std::fs::write(
        &program,
        "#!/bin/sh\necho \"$PWD|$GIT_LITERAL_PATHSPECS|$LC_ALL|$*\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let tree = dir.path().canonicalize().unwrap();
    let process = Process {
        program: program.display().to_string(),
        store: tree.clone(),
        removals: Vec::new(),
        timeout: std::time::Duration::from_secs(5),
        tree: true,
        bare: false,
    };
    let out = process
        .run(&["rev-parse".to_owned(), "HEAD".to_owned()])
        .unwrap();
    let said = String::from_utf8(out.stdout).unwrap();
    let locale = std::env::var("LC_ALL").unwrap_or_default();
    assert_eq!(
        said,
        format!("{}|1|{locale}|rev-parse HEAD\n", tree.display())
    );
}
