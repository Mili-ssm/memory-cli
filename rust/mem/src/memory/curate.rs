//! Mirrors `memory_cli/commands/curate.py` (`cmd_curate`).
//!
//! `mem curate`, native for `[--root ROOT] curate [--project | --global | --notes | --done [--project | --global]]`: the read-only curation queue
//! (`mem_core::memories::curate`) and the notes queue (`mem_core::notes::curate_notes`). Every other form (`--done`, `--new-since`, `apply`, `--safe`,
//! `--from`, both scopes at once, an `=` form, an abbreviation, `--help`, a parse error) goes to `mem-py`
//! unchanged, and so does a queue this port does not word like Python.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::memories::{CurateCall, CurateOnly, Outcome, curate, curate_done};
use mem_core::notes::curate_notes;
use std::ffi::OsString;

/// What the words ask for.
#[derive(Debug, PartialEq, Eq)]
enum Form {
    Queue(CurateOnly),
    Notes,
    /// `--done`, for the scopes given.
    Done(CurateOnly),
}

/// The form the words ask for; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Form> {
    match rest {
        [] => Some(Form::Queue(CurateOnly::Both)),
        [word] => match word.to_str()? {
            "--project" => Some(Form::Queue(CurateOnly::Project)),
            "--global" => Some(Form::Queue(CurateOnly::Global)),
            "--notes" => Some(Form::Notes),
            "--done" => Some(Form::Done(CurateOnly::Both)),
            _ => None,
        },
        [a, b] => match (a.to_str()?, b.to_str()?) {
            ("--done", "--project") | ("--project", "--done") => {
                Some(Form::Done(CurateOnly::Project))
            }
            ("--done", "--global") | ("--global", "--done") => Some(Form::Done(CurateOnly::Global)),
            _ => None,
        },
        _ => None,
    }
}

/// Runs `mem curate` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["curate"])?;
    let form = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let (only, writes) = match form {
        Form::Queue(only) => (only, false),
        Form::Done(only) => (only, true),
        Form::Notes => {
            let root = root.filter(|folder| files::is_dir(folder))?;
            return answer(curate_notes(&root));
        }
    };
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = std::env::current_dir().ok()?;
    let today = config::today(&env);
    let call = CurateCall {
        env: &env,
        cwd: &cwd,
        store,
        only,
        today: &today,
    };
    answer(if writes {
        curate_done(&call)
    } else {
        curate(&call)
    })
}

/// Prints what the engine answered; `None` for a deferral.
fn answer(outcome: Outcome) -> Option<i32> {
    match outcome {
        Outcome::Defer(_) => None,
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => Some(
            cli::emit(stdout.as_bytes(), stderr.as_bytes())
                .err()
                .unwrap_or(code),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{Form, parse};
    use mem_core::memories::CurateOnly;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_scope_words_are_native() {
        assert_eq!(parse(&words(&[])), Some(Form::Queue(CurateOnly::Both)));
        assert_eq!(
            parse(&words(&["--project"])),
            Some(Form::Queue(CurateOnly::Project))
        );
        assert_eq!(
            parse(&words(&["--global"])),
            Some(Form::Queue(CurateOnly::Global))
        );
        assert_eq!(parse(&words(&["--notes"])), Some(Form::Notes));
        assert_eq!(
            parse(&words(&["--done"])),
            Some(Form::Done(CurateOnly::Both))
        );
        assert_eq!(
            parse(&words(&["--project", "--done"])),
            Some(Form::Done(CurateOnly::Project))
        );
        assert_eq!(
            parse(&words(&["--done", "--global"])),
            Some(Form::Done(CurateOnly::Global))
        );
        for other in [
            vec!["--done", "--notes"],
            vec!["--done", "--done"],
            vec!["--project", "--global"],
            vec!["--notes", "--notes"],
            vec!["apply"],
            vec!["--proj"],
            vec!["--project", "--global"],
            vec!["--project=1"],
            vec!["--all"],
        ] {
            assert_eq!(parse(&words(&other)), None, "{other:?}");
        }
    }
}
