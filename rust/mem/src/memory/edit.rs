//! Mirrors `memory_cli/commands/memory/edit.py` (`cmd_memory`).
//!
//! Not `../edit.rs`, which is `mem new` (`commands/edit.py`).
//!
//! `mem memory edit HANDLE`, native for `[--root ROOT] memory edit HANDLE [--claim TEXT] [--context TEXT]
//! [--short TEXT] [--user-read] [--reworded] [--topic TEXT] [--no-load | --index-only | --load] [--shrink]
//! [--body-file PATH|-] [--reword-failed] [--owner-approved] [--global]`, each option given once and spelled in full
//! with its value in the next word (`mem_core::memories::edit`). `--body-file -` reads standard input whole before
//! the decision (`stdin.rs`: a deferral after the read hands the bytes to `mem-py`). `--help`, a second load switch,
//! a value that starts with a dash, an `=` form, a parse error, an abbreviated option or a call the engine cannot
//! answer like Python before it writes goes to `mem-py` unchanged: the decision is made before the lock and the
//! first write.

use super::settle;
use crate::cli::{Handled, OrDefer};
use crate::{cli, stdin};
use mem_core::config::{self, Env};
use mem_core::memories::{EditLoad, EditOptions, HandleCall, asks_nothing, edit};
use mem_core::platform::sandbox;
use std::ffi::OsString;

/// The handle and the options of a call this binary answers.
struct Words<'a> {
    handle: &'a str,
    is_global: bool,
    approved: bool,
    options: EditOptions<'a>,
}

/// The value after a text option: the next word, unless it starts with a dash.
fn value<'a>(given: &mut std::slice::Iter<'a, OsString>) -> Option<&'a str> {
    given.next()?.to_str().filter(|text| !text.starts_with('-'))
}

/// The value after `--body-file`: a path, or `-` for standard input.
fn body_value<'a>(given: &mut std::slice::Iter<'a, OsString>) -> Option<&'a str> {
    given
        .next()?
        .to_str()
        .filter(|text| *text == "-" || !text.starts_with('-'))
}

const NOTHING_ASKED: &str = "memory edit needs --claim, --context, --body-file, --short, --topic, --no-load, --index-only or --load";

/// The words after `memory edit`; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let mut handle = None;
    let mut words = Words {
        handle: "",
        is_global: false,
        approved: false,
        options: EditOptions::default(),
    };
    let options = &mut words.options;
    let mut given = rest.iter();
    while let Some(word) = given.next() {
        match word.to_str()? {
            "--claim" => options.claim.replace(value(&mut given)?).is_none(),
            "--context" => options.context.replace(value(&mut given)?).is_none(),
            "--short" => options.short.replace(value(&mut given)?).is_none(),
            "--topic" => options.topic.replace(value(&mut given)?).is_none(),
            "--no-load" => options.load.replace(EditLoad::Never).is_none(),
            "--index-only" => options.load.replace(EditLoad::IndexOnly).is_none(),
            "--load" => options.load.replace(EditLoad::Remove).is_none(),
            "--body-file" => options.body_file.replace(body_value(&mut given)?).is_none(),
            "--reword-failed" => !std::mem::replace(&mut options.reword_failed, true),
            "--user-read" => !std::mem::replace(&mut options.user_read, true),
            "--reworded" => !std::mem::replace(&mut options.reworded, true),
            "--shrink" => !std::mem::replace(&mut options.shrink, true),
            "--owner-approved" => !std::mem::replace(&mut words.approved, true),
            "--global" => !std::mem::replace(&mut words.is_global, true),
            text if text.starts_with('-') => false,
            text => handle.replace(text).is_none(),
        }
        .then_some(())?;
    }
    words.handle = handle?;
    Some(words)
}

/// Runs `mem memory edit` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["memory"]).or_not_mine()?;
    let words = parse(rest.strip_prefix(&[OsString::from("edit")]).or_not_mine()?)
        .or_unparsed(&["memory"], rest)?;
    let env = Env::from_process();
    // Python's refusal (`--body-file` outside the readable folders) comes once its parser accepted the line
    if let Some(path) = words.options.body_file
        && let Err(done) = cli::sandbox_gate(&env, "memory", &[("body_file", path)])
    {
        return done;
    }
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let today = config::today(&env);
    if asks_nothing(&words.options) {
        return Ok(cli::usage_refusal(NOTHING_ASKED));
    }
    let call = HandleCall {
        env: &env,
        cwd: &cwd,
        store,
        handle: words.handle,
        is_global: words.is_global,
        because: None,
        approved: words.approved,
        today: &today,
        sandboxed: sandbox::active(&env),
    };
    let edited = edit(&call, &words.options, &|| {
        stdin::python_text(stdin::read_all()?, &env)
    });
    let handled = cli::answer(edited.outcome);
    if edited.settle_check {
        settle::start::if_due(&env, store, &today);
    }
    handled
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    #[test]
    fn the_options_of_an_edit_are_taken_once_each() {
        let call = argv(&[
            "m:a",
            "--claim",
            "new",
            "--short",
            "",
            "--user-read",
            "--global",
        ]);
        let parsed = parse(&call).expect("native");
        assert_eq!(parsed.options.claim, Some("new"));
        assert_eq!(parsed.options.short, Some(""));
        assert!(parsed.options.user_read && parsed.is_global);
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            vec![],
            vec!["a", "b"],
            vec!["a", "--body-file"],
            vec!["a", "--body-file", "-x"],
            vec!["a", "--reword-failed", "--reword-failed"],
            vec!["a", "--claim"],
            vec!["a", "--claim", "-x"],
            vec!["a", "--claim=x"],
            vec!["a", "--clai", "x"],
            vec!["a", "--claim", "x", "--claim", "y"],
            vec!["a", "--no-load", "--load"],
            vec!["a", "--load", "--load"],
            vec!["a", "-h"],
        ] {
            assert!(parse(&argv(&other)).is_none(), "{other:?}");
        }
    }

    #[test]
    fn a_body_file_and_a_failed_rewording_are_options_of_the_edit() {
        let call = argv(&["a", "--body-file", "-", "--reword-failed"]);
        let parsed = parse(&call).expect("native");
        assert_eq!(parsed.options.body_file, Some("-"));
        assert!(parsed.options.reword_failed);
    }
}
