//! Mirrors `memory_cli/commands/memory/edit.py` (`cmd_memory`).
//!
//! Not `../edit.rs`, which is `mem new` (`commands/edit.py`).
//!
//! `mem memory edit HANDLE`, native for `[--root ROOT] memory edit HANDLE [--claim TEXT] [--context TEXT]
//! [--short TEXT] [--user-read] [--reworded] [--topic TEXT] [--no-load | --index-only | --load] [--shrink]
//! [--owner-approved] [--global]`, each option given once and spelled in full with its value in the next word
//! (`mem_core::memories::edit`). `--body-file` and `--reword-failed` are named in the hand-over (`left_to_python`);
//! `--help`, a second load switch, a value that
//! starts with a dash, an `=` form, a parse error, an abbreviated option or a call the engine cannot answer like
//! Python before it writes goes to `mem-py` unchanged: the decision is made before the lock and the first write.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{Deferral, EditLoad, EditOptions, HandleCall, Kind, edit};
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

/// What an option that Python accepts and this port does not read is called in the hand-over: the first of `words`
/// that names one. A line argparse refuses keeps the classifier's answer (only Python's wording is left).
fn left_to_python(rest: &[OsString], held: Deferral) -> Deferral {
    let why = rest.iter().find_map(|word| match word.to_str()? {
        "--body-file" => Some("a lesson body read from a file"),
        "--reword-failed" => Some("noting the version a rewording gave up on"),
        _ => None,
    });
    match why {
        Some(why) if held.kind == Kind::Unported => Deferral::new(Kind::Unported, why),
        _ => held,
    }
}

/// Runs `mem memory edit` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["memory"]).or_not_mine()?;
    let words = parse(rest.strip_prefix(&[OsString::from("edit")]).or_not_mine()?)
        .or_unparsed(&["memory"], rest)
        .map_err(|held| left_to_python(rest, held))?;
    let env = Env::from_process();
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let today = config::today(&env);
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
    cli::answer(edit(&call, &words.options))
}

#[cfg(test)]
mod tests {
    use super::{left_to_python, parse};
    use crate::cli::argv;
    use mem_core::memories::{Deferral, Kind};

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
            vec!["a", "--body-file", "x"],
            vec!["a", "--reword-failed"],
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
    fn a_body_or_a_failed_rewording_is_named_in_the_hand_over() {
        let unported = || Deferral::new(Kind::Unported, "generic");
        for (call, why) in [
            (
                argv(&["a", "--body-file", "x"]),
                "a lesson body read from a file",
            ),
            (
                argv(&["a", "--reword-failed"]),
                "noting the version a rewording gave up on",
            ),
        ] {
            assert_eq!(left_to_python(&call, unported()).why, why);
        }
        let refused = Deferral::new(Kind::ByteExact, "usage");
        assert_eq!(
            left_to_python(&argv(&["--reword-failed"]), refused.clone()),
            refused
        );
        assert_eq!(
            left_to_python(&argv(&["a", "--claim"]), unported()).why,
            "generic"
        );
    }
}
