//! Mirrors `memory_cli/commands/admin.py` (`_merge_file`, `_is_project_path`): git's merge driver for a memory file.
//!
//! `mem [--root ROOT] history merge-file BASE OURS THEIRS [PATH]`: the merged text goes over OURS (exit 0);
//! otherwise OURS holds both sides between conflict markers, made by `git merge-file`, and the exit is 1, whatever
//! went wrong (a half-resolved file must never look merged). The store is not read: `--root` is ignored, as Python's.
//!
//! The merge itself is `mem_core::memories::merge_texts`; this is the edge: read, write, and the git fallback.
//! A file that cannot be read or is not UTF-8, records the merge cannot judge and a failed write give the cause on
//! stderr and fall back to `git merge-file` on the files as they are; without git, OURS is left untouched. Exit 1.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::files::io_error;
use mem_core::memories::{Merge, Scope, merge_texts};
use mem_core::py;
use mem_core::store_history::git_run::{Fault, Process, Runner};
use std::ffi::OsString;
use std::fs;
use std::path::Path;

/// `GIT_MERGE_FILE_MAX_CONFLICTS`: `git merge-file` exits with the conflict count, capped here; more is a failure.
const MAX_CONFLICTS: i32 = 127;
/// The longest cause printed, in characters.
const CAUSE_LIMIT: usize = 300;

/// The files git names and, when it passes it (`%P`), the path of the record in the store.
struct Files<'a> {
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
    path: Option<&'a str>,
}

/// `None` for any other shape: an option, a missing or extra word, a word that is not text.
fn parse(words: &[OsString]) -> Option<Files<'_>> {
    let words: Vec<&str> = words
        .iter()
        .map(|word| word.to_str().filter(|text| !cli::is_option(text)))
        .collect::<Option<_>>()?;
    match words[..] {
        [base, ours, theirs] => Some(Files {
            base,
            ours,
            theirs,
            path: None,
        }),
        [base, ours, theirs, path] => Some(Files {
            base,
            ours,
            theirs,
            path: Some(path),
        }),
        _ => None,
    }
}

/// `_is_project_path`: a record under `projects/`.
fn scope_of(path: Option<&str>) -> Scope {
    match path {
        Some(path) if path.replace('\\', "/").starts_with("projects/") => Scope::Project,
        _ => Scope::Global,
    }
}

/// The text of a file, or why it cannot be merged here.
fn read(path: &str) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|error| {
        let failed = io_error(Path::new(path), &error);
        format!("cannot read {path}: {}", failed.message)
    })?;
    String::from_utf8(bytes).map_err(|_| format!("{path} is not UTF-8 text"))
}

/// Merges the records and writes OURS: `true` when done, `false` for a conflict, `Err` when it cannot be judged.
fn merge(files: &Files) -> Result<bool, String> {
    let (base, ours, theirs) = (read(files.base)?, read(files.ours)?, read(files.theirs)?);
    // both sides added the file: git passes an empty base
    let base = (!base.is_empty()).then_some(base.as_str());
    match merge_texts(base, &ours, &theirs, scope_of(files.path)) {
        Merge::Merged(text) => fs::write(files.ours, text).map(|()| true).map_err(|error| {
            let failed = io_error(Path::new(files.ours), &error);
            format!("{}: {}", failed.name, failed.message)
        }),
        Merge::Unsupported(why) => Err(format!("cannot merge these records: {why}")),
        Merge::Conflict => Ok(false),
    }
}

/// What `git merge-file OURS BASE THEIRS` says went wrong, `None` when it ran (a conflict count is no failure).
fn git_failure(files: &Files) -> Option<String> {
    let Some(git) = Process::without_store() else {
        return Some("no git on the PATH: the two sides are left unmerged".to_owned());
    };
    let args = ["merge-file", files.ours, files.base, files.theirs].map(str::to_owned);
    match git.run(&args) {
        Ok(done) if (0..=MAX_CONFLICTS).contains(&done.code) => None,
        Ok(done) => {
            let stderr = String::from_utf8_lossy(&done.stderr).into_owned();
            let said = py::strip(&stderr);
            Some(
                if said.is_empty() {
                    "git merge-file failed"
                } else {
                    said
                }
                .to_owned(),
            )
        }
        Err(Fault::Timeout(why) | Fault::Spawn(why)) => Some(format!("git merge-file: {why}")),
    }
}

/// Runs `mem history merge-file` and returns its exit code; `None` when the call is not one this binary handles.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (_root, rest) = cli::split_args(args, &["history"]).or_not_mine()?;
    let [word, words @ ..] = rest else {
        return cli::not_mine();
    };
    if word != "merge-file" {
        return cli::not_mine();
    }
    let files = parse(words).or_unparsed(&["history", "merge-file"], words)?;
    let cause = match merge(&files) {
        Ok(true) => return Ok(0),
        Ok(false) => None,
        Err(cause) => Some(cause),
    };
    // the first cause wins
    let git_cause = git_failure(&files);
    if let Some(cause) = cause.or(git_cause) {
        let cause: String = py::squash(&cause).chars().take(CAUSE_LIMIT).collect();
        return Ok(cli::finish(
            b"",
            format!("mem history merge-file: {cause}\n").as_bytes(),
            1,
        ));
    }
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::{Scope, parse, scope_of};
    use crate::cli::argv;

    #[test]
    fn three_or_four_plain_words_are_the_call_and_anything_else_is_not() {
        assert!(parse(&argv(&["b", "o", "t"])).is_some_and(|f| f.path.is_none()));
        assert!(
            parse(&argv(&["b", "o", "t", "projects/x/a.md"])).is_some_and(|f| f.path.is_some())
        );
        assert!(parse(&argv(&["b", "o"])).is_none());
        assert!(parse(&argv(&["b", "o", "t", "p", "extra"])).is_none());
        assert!(parse(&argv(&["b", "-o", "t"])).is_none());
    }

    #[test]
    fn only_a_path_under_projects_is_a_project_record() {
        assert_eq!(scope_of(Some("projects/x/a.md")), Scope::Project);
        assert_eq!(scope_of(Some("projects\\x\\a.md")), Scope::Project);
        assert_eq!(scope_of(Some("memories/a.md")), Scope::Global);
        assert_eq!(scope_of(Some("myprojects/a.md")), Scope::Global);
        assert_eq!(scope_of(None), Scope::Global);
    }
}
