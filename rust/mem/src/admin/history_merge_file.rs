//! Mirrors `memory_cli/commands/admin.py` (`_merge_file`, `_is_project_path`): git's merge driver for a memory file.
//!
//! `mem [--root ROOT] history merge-file BASE OURS THEIRS [PATH]`: the merged text goes over OURS (exit 0);
//! otherwise OURS holds both sides between conflict markers, made by `git merge-file`, and the exit is 1, whatever
//! went wrong (a half-resolved file must never look merged). The store is not read: `--root` is ignored, as Python's.
//!
//! The merge itself is `mem_core::memories::merge_texts`; this is the edge: read, write, and the git fallback.
//! Handed over to Python before any write: a file that cannot be read or is not UTF-8 (Python words the exception
//! after `mem history merge-file:`, `ByteExact`), a merge this port does not answer as Python does (`Unported`), no git
//! for the fallback. A failed write is Python's too: the exception is the cause, `git merge-file` runs on OURS as it
//! is left (possibly truncated), and the exit is 1; there is no hand-over after the write starts.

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
        .map(|word| word.to_str().filter(|text| !text.starts_with('-')))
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

/// The text of a file, or the hand-over for one Python's exception would word.
fn read(path: &str) -> Result<String, mem_core::memories::Deferral> {
    let bytes = fs::read(path).or_else(|_| {
        cli::byte_exact("a merge file that cannot be read: Python words the exception")
    })?;
    String::from_utf8(bytes).or_else(|_| cli::byte_exact("a merge file that is not UTF-8"))
}

/// What `git merge-file OURS BASE THEIRS` says went wrong, `None` when it ran (a conflict count is no failure).
fn git_failure(files: &Files) -> Result<Option<String>, mem_core::memories::Deferral> {
    let git = Process::without_store().or_unported("no git on the PATH for the fallback")?;
    let args = ["merge-file", files.ours, files.base, files.theirs].map(str::to_owned);
    Ok(match git.run(&args) {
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
    })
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
    let (base, ours, theirs) = (read(files.base)?, read(files.ours)?, read(files.theirs)?);
    // both sides added the file: git passes an empty base
    let base = (!base.is_empty()).then_some(base.as_str());
    // the fallback's git is found before OURS is written: a hand-over after the write would merge a changed file
    if Process::without_store().is_none() {
        return cli::unported("no git on the PATH for the fallback");
    }
    let mut cause = None;
    match merge_texts(base, &ours, &theirs, scope_of(files.path)) {
        Merge::Merged(text) => match fs::write(files.ours, text) {
            Ok(()) => return Ok(0),
            Err(error) => {
                let failed = io_error(Path::new(files.ours), &error);
                cause = Some(format!("{}: {}", failed.name, failed.message));
            }
        },
        Merge::Unsupported(why) => return cli::unported(why),
        Merge::Conflict => {}
    }
    // the first cause wins
    let git_cause = git_failure(&files)?;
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
