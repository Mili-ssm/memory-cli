//! The git half of a project synthesis (`syntheses/project.py`: `_git`, `worktree`, `head_commit`, `freshness`,
//! `covers_uncommitted`): which working tree the call is in, the commit a part is stamped with, and whether the files a
//! part covers changed since. Git runs through `git_run::Process::in_tree`; a call that fails, times out or prints text
//! that is not UTF-8 is `None`, as `_git` answers it.

use crate::config::Env;
use crate::memories::locations::git_path;
use crate::py;
use crate::store_history::git_run::{Process, Runner};
use std::path::{Path, PathBuf};

const PROJECT_DIR: &str = ".memory";
/// `MIN_STATUS_ENTRY`: the `XY ` prefix plus one character of path.
const MIN_STATUS_ENTRY: usize = 3;

/// `_git`: the standard output (text mode) of a call that exits 0 in `tree`.
fn git(tree: &Path, args: &[&str]) -> Option<String> {
    let owned: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let done = Process::in_tree(tree.to_path_buf())?.run(&owned).ok()?;
    if done.code != 0 {
        return None;
    }
    let text = String::from_utf8(done.stdout).ok()?;
    Some(py::universal_newlines(&text))
}

/// `worktree`: the project root when `MEM_PROJECT` names the project, else the top of the repository at `cwd`, else
/// the project root.
pub(super) fn worktree(cwd: &Path, project_root: &Path, env: &Env) -> PathBuf {
    if env.get("MEM_PROJECT").is_some() {
        return project_root.to_path_buf();
    }
    git(cwd, &["rev-parse", "--show-toplevel"])
        .map(|out| py::strip(&out).to_owned())
        .filter(|top| !top.is_empty())
        .map_or_else(|| project_root.to_path_buf(), |top| git_path(&top))
}

/// `head_commit`: the first 12 digits of `HEAD`, when git gives them.
pub(super) fn head_commit(tree: &Path) -> Option<String> {
    let out = git(tree, &["rev-parse", "HEAD"])?;
    let sha: String = py::strip(&out).chars().take(12).collect();
    let hex = sha.len() == 12
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    hex.then_some(sha)
}

/// `_names`: the paths of a `-z` listing; a status listing skips the second path of a rename or copy.
fn names(out: &str, status: bool) -> Vec<String> {
    let entries = out.split('\0');
    if !status {
        return entries
            .filter(|e| !e.is_empty())
            .map(str::to_owned)
            .collect();
    }
    let mut found = Vec::new();
    let mut skip = false;
    for entry in entries {
        if skip {
            skip = false;
        } else if entry.chars().count() > MIN_STATUS_ENTRY {
            let mut chars = entry.chars();
            let (x, y) = (chars.next(), chars.next());
            found.push(chars.skip(1).collect());
            skip = [x, y].iter().any(|c| matches!(c, Some('R' | 'C')));
        }
    }
    found
}

/// `git ARGS -- PATHS`.
fn listed(tree: &Path, args: &[&str], paths: &[String]) -> Option<String> {
    let all: Vec<&str> = args
        .iter()
        .copied()
        .chain(std::iter::once("--"))
        .chain(paths.iter().map(String::as_str))
        .collect();
    git(tree, &all)
}

/// `freshness`: what a stamp says about the files it covers, since the commit it was written at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Freshness {
    Fresh,
    Changed,
    Unknown,
}

impl Freshness {
    pub(super) fn word(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Changed => "changed",
            Self::Unknown => "unknown",
        }
    }
}

/// `freshness`: `Unknown` where git cannot say (no commit in the stamp or in the repository, a failed call).
pub(super) fn freshness(tree: &Path, commit: Option<&str>, paths: &[String]) -> Freshness {
    let Some(commit) = commit else {
        return Freshness::Unknown;
    };
    if git(tree, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_none() {
        return Freshness::Unknown;
    }
    let diff = listed(
        tree,
        &["diff", "--no-relative", "--name-only", "-z", commit],
        paths,
    );
    let status = listed(
        tree,
        &["status", "--porcelain", "-z", "--untracked-files=all"],
        paths,
    );
    let (Some(diff), Some(status)) = (diff, status) else {
        return Freshness::Unknown;
    };
    let Some(prefix) = git(tree, &["rev-parse", "--show-prefix"]) else {
        return Freshness::Unknown;
    };
    let own = format!("{}{PROJECT_DIR}/", py::strip(&prefix));
    let touched = names(&diff, false)
        .into_iter()
        .chain(names(&status, true))
        .any(|name| !name.starts_with(&own));
    if touched || paths.iter().any(|p| !tree.join(p).exists()) {
        Freshness::Changed
    } else {
        Freshness::Fresh
    }
}

/// `covers_uncommitted` for a `commit` that is `HEAD`: `freshness` is `changed`.
pub(super) fn changed(tree: &Path, commit: &str, paths: &[String]) -> bool {
    freshness(tree, Some(commit), paths) == Freshness::Changed
}

#[cfg(test)]
mod tests {
    use super::names;

    #[test]
    fn a_status_listing_skips_the_second_path_of_a_rename() {
        let out = "R  new.txt\0old.txt\0?? other.txt\0 M a.txt\0";
        assert_eq!(names(out, true), ["new.txt", "other.txt", "a.txt"]);
        assert_eq!(names("a\0b\0\0", false), ["a", "b"]);
    }

    #[test]
    fn a_short_status_entry_has_no_path() {
        assert_eq!(names("?? \0 M x\0", true), ["x"]);
    }
}
