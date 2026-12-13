//! Mirrors `memory_cli/commands/curate.py` (`cmd_curate`).
//!
//! `mem curate`, native for `[--root ROOT] curate` with any of `--project`, `--global`, `--notes` and `--done`, each at
//! most once: the read-only curation queue (`mem_core::memories::curate`), the pass record (`--done`) and the notes
//! queue (`mem_core::notes::curate_notes`; Python looks at `--notes` before the scope and `--done`, so they do not
//! change it). `--new-since EPOCH` (a count of files, with the local-time cutoff and the integrate log) and the rest
//! (`apply`, `--safe`, `--from`, an `=` form, an abbreviation, `--help`, a parse error) go to `mem-py` unchanged, and
//! so does a queue this port does not word like Python.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::memories::{CurateCall, CurateOnly, curate, curate_done};
use mem_core::notes::curate_notes;
use mem_core::platform::sandbox;
use mem_core::py;
use std::ffi::OsString;

/// What the words ask for.
#[derive(Debug, PartialEq, Eq)]
enum Form {
    Queue(CurateOnly),
    Notes,
    /// `--done`, for the scopes given.
    Done(CurateOnly),
    /// `--new-since EPOCH` (which wins over everything but `apply`).
    NewSince,
}

/// The scope the flags name, `None` when both are given (argparse refuses that).
fn scope(project: bool, global: bool) -> Option<CurateOnly> {
    match (project, global) {
        (false, false) => Some(CurateOnly::Both),
        (true, false) => Some(CurateOnly::Project),
        (false, true) => Some(CurateOnly::Global),
        (true, true) => None,
    }
}

/// The form the words ask for; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Form> {
    let (mut project, mut global, mut notes, mut done, mut new_since) =
        (false, false, false, false, false);
    let mut words = rest.iter().map(|word| word.to_str());
    while let Some(word) = words.next() {
        let on = match word? {
            "--project" => &mut project,
            "--global" => &mut global,
            "--notes" => &mut notes,
            "--done" => &mut done,
            "--new-since" => {
                let epoch = words.next()??;
                py::float(epoch).filter(|_| !epoch.trim().starts_with('-'))?;
                &mut new_since
            }
            _ => return None,
        };
        if std::mem::replace(on, true) {
            return None;
        }
    }
    let only = scope(project, global)?;
    Some(if new_since {
        Form::NewSince
    } else if notes {
        Form::Notes
    } else if done {
        Form::Done(only)
    } else {
        Form::Queue(only)
    })
}

/// Runs `mem curate` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["curate"]).or_not_mine()?;
    let form = parse(rest).or_unparsed(&["curate"], rest)?;
    let env = Env::from_process();
    let root = cli::resolve_store(root_arg, &env)?;
    let (only, writes) = match form {
        Form::Queue(only) => (only, false),
        Form::Done(only) => (only, true),
        Form::NewSince => {
            return cli::unported(
                "a count of files written since a time: the local-time cutoff, the integrate log and file times",
            );
        }
        Form::Notes => {
            let root = root
                .filter(|folder| files::is_dir(folder))
                .or_unported("a store folder that does not exist")?;
            return cli::answer(curate_notes(&root));
        }
    };
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let today = config::today(&env);
    let call = CurateCall {
        env: &env,
        cwd: &cwd,
        store,
        only,
        today: &today,
        sandboxed: sandbox::active(&env),
    };
    cli::answer(if writes {
        curate_done(&call)
    } else {
        curate(&call)
    })
}

#[cfg(test)]
mod tests {
    use super::{Form, parse};
    use crate::cli::argv;
    use mem_core::memories::CurateOnly;

    #[test]
    fn the_flags_in_any_order_pick_one_form() {
        let form = |words: &[&str]| parse(&argv(words));
        assert_eq!(form(&[]), Some(Form::Queue(CurateOnly::Both)));
        assert_eq!(
            form(&["--project"]),
            Some(Form::Queue(CurateOnly::Project))
        );
        assert_eq!(form(&["--global"]), Some(Form::Queue(CurateOnly::Global)));
        assert_eq!(form(&["--done"]), Some(Form::Done(CurateOnly::Both)));
        assert_eq!(
            form(&["--project", "--done"]),
            Some(Form::Done(CurateOnly::Project))
        );
        assert_eq!(
            form(&["--done", "--global"]),
            Some(Form::Done(CurateOnly::Global))
        );
        // `--notes` is looked at before the scope and `--done`; `--new-since` before `--notes`
        for notes in [
            vec!["--notes"],
            vec!["--done", "--notes"],
            vec!["--notes", "--project"],
            vec!["--global", "--notes", "--done"],
        ] {
            assert_eq!(form(&notes), Some(Form::Notes), "{notes:?}");
        }
        for since in [
            vec!["--new-since", "0"],
            vec!["--done", "--new-since", "1.5"],
            vec!["--notes", "--new-since", "1e3", "--project"],
        ] {
            assert_eq!(form(&since), Some(Form::NewSince), "{since:?}");
        }
    }

    #[test]
    fn everything_else_is_left_to_the_classifier() {
        for other in [
            vec!["--done", "--done"],
            vec!["--project", "--global"],
            vec!["--notes", "--global", "--project"],
            vec!["--notes", "--notes"],
            vec!["--new-since"],
            vec!["--new-since", "abc"],
            vec!["--new-since", "-5"],
            vec!["--new-since", "0", "--new-since", "1"],
            vec!["--new-since", "0", "--project", "--global"],
            vec!["--new-since=0"],
            vec!["apply"],
            vec!["--proj"],
            vec!["--project=1"],
            vec!["--all"],
        ] {
            assert_eq!(parse(&argv(&other)), None, "{other:?}");
        }
    }
}
