//! `mem history init` (`store_history/commit.py::init`): make the store a repository. Python runs `git init -q`, sets
//! a local identity, appends the lines `.gitignore` lacks and commits everything present under the commit lock. The
//! port does the same in the same order; the commit is [`commit_if_changed`] without the gate that holds files back
//! (`init` passes no validator).
//!
//! Read, decide, write: [`ignore_append`] decides the `.gitignore` text from what is there, and [`run`] is the
//! effects.

use super::commit::{LOCAL_DIRS, Report, Request, commit_if_changed};
use super::git_run::{self, GitError, Runner};
use crate::files::io_error;
use crate::platform::safe_io;
use crate::platform::store_write::{CURATION_LOG, SETTLE_STATE};
use crate::py::splitlines;
use std::path::Path;
use std::time::Duration;

/// The message of the first commit.
const MESSAGE: &str = "mem history init";
/// `IGNORED_FILES`: the lines after the folders.
const IGNORED_FILES: [&str; 7] = [
    "research/*/data/",
    ".*.tmp",
    ".merge_file_*",
    CURATION_LOG,
    ".settle-log",
    SETTLE_STATE,
    ".settle-lock",
];

/// `_ignore_lines`: the text to append to a `.gitignore` whose text (universal newlines) is `existing`; `None` when
/// the file is there and holds every line.
#[must_use]
pub fn ignore_append(existing: Option<&str>) -> Option<String> {
    let mut names = LOCAL_DIRS.to_vec();
    names.sort_unstable();
    let mut wanted: Vec<String> = names.iter().map(|name| format!("{name}/")).collect();
    wanted.extend(IGNORED_FILES.iter().map(|line| (*line).to_owned()));
    let text = existing.unwrap_or("");
    let have = splitlines(text);
    let missing: Vec<&String> = wanted
        .iter()
        .filter(|line| !have.contains(&line.as_str()))
        .collect();
    if existing.is_some() && missing.is_empty() {
        return None;
    }
    let prefix = if !have.is_empty() && !text.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    let mut text = prefix.to_owned();
    for line in missing {
        text.push_str(line);
        text.push('\n');
    }
    Some(text)
}

/// What `init` is asked.
pub struct Init<'a> {
    pub store: &'a Path,
    /// The text [`ignore_append`] decided.
    pub ignore: Option<&'a str>,
    /// `time.time()`, for the age of a left-over `index.lock`.
    pub now: f64,
    pub state: Option<&'a Path>,
    pub lock_wait: Duration,
}

/// What `init` did: the short id of the first commit (`None`: nothing to commit), or the text of the failure
/// (`mem: history: <text>`, exit 1).
///
/// # Errors
/// The failure text of the step that stopped it; the steps before it stay done, as in Python.
pub fn run(runner: &dyn Runner, request: &Init) -> Result<Option<String>, String> {
    let steps: [&[&str]; 3] = [
        &["init", "-q"],
        &["config", "user.name", "mem"],
        &["config", "user.email", "mem@localhost"],
    ];
    for args in steps {
        git_run::git(runner, args).map_err(|GitError(text)| text)?;
    }
    if let Some(text) = request.ignore {
        let path = request.store.join(".gitignore");
        safe_io::append_text(&path, text).map_err(|error| io_error(&path, &error).message)?;
    }
    let message = |_: usize| MESSAGE.to_owned();
    let Report { commit, error, .. } = commit_if_changed(
        runner,
        &Request {
            store: request.store,
            message: &message,
            validate: None,
            lock_wait: request.lock_wait,
            now: request.now,
            state: request.state,
        },
    );
    match error {
        Some(text) => Err(text),
        None => Ok(commit),
    }
}

#[cfg(test)]
mod tests {
    use super::ignore_append;

    const ALL: &str = ".playwright-mcp/\n.pytest_cache/\n.sources/\n.venv/\n__pycache__/\nnode_modules/\ntarget/\nresearch/*/data/\n.*.tmp\n.merge_file_*\n.curation-log\n.settle-log\n.settle-state.json\n.settle-lock\n";

    #[test]
    fn a_missing_file_gets_every_line_in_sorted_folder_order() {
        assert_eq!(ignore_append(None).as_deref(), Some(ALL));
        assert_eq!(ignore_append(Some("")).as_deref(), Some(ALL));
    }

    #[test]
    fn a_file_with_every_line_is_left_alone() {
        assert_eq!(ignore_append(Some(ALL)), None);
    }

    #[test]
    fn a_last_line_without_a_newline_gets_one_before_the_missing_lines() {
        let text = ignore_append(Some("*.pyc\n.venv/")).expect("missing lines");
        assert!(text.starts_with("\n.playwright-mcp/\n"));
        assert!(!text.contains("\n.venv/\n"));
    }
}
