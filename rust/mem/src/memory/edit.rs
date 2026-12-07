//! Mirrors `memory_cli/commands/memory/edit.py` (`cmd_memory`).
//!
//! Not `../edit.rs`, which is `mem new` (`commands/edit.py`).
//!
//! `mem memory edit HANDLE`, native for `[--root ROOT] memory edit HANDLE [--claim TEXT] [--context TEXT]
//! [--short TEXT] [--user-read] [--reworded] [--topic TEXT] [--no-load | --index-only | --load] [--shrink]
//! [--owner-approved] [--global]`, each option given once and spelled in full with its value in the next word
//! (`mem_core::memories::edit`). `--body-file`, `--reword-failed`, `--help`, a second load switch, a value that
//! starts with a dash, an `=` form, a parse error, an abbreviated option or a call the engine cannot answer like
//! Python before it writes goes to `mem-py` unchanged: the decision is made before the lock and the first write.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::{EditLoad, EditOptions, HandleCall, Outcome, edit};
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

/// Runs `mem memory edit` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["memory"])?;
    let words = parse(rest.strip_prefix(&[OsString::from("edit")])?)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = std::env::current_dir().ok()?;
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
    };
    match edit(&call, &words.options) {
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
    use super::parse;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_options_of_an_edit_are_taken_once_each() {
        let call = words(&[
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
            assert!(parse(&words(&other)).is_none(), "{other:?}");
        }
    }
}
