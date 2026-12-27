//! Mirrors `memory_cli/commands/memory/marks.py` (`cmd_refute`, `cmd_forget`) and `moves.py` (`cmd_restore`).
//!
//! `mem refute`, `mem forget` and `mem restore` of a memory, native for `[--root ROOT] refute|forget HANDLE [--global]
//! [--because TEXT] [--owner-approved]` and `[--root ROOT] restore HANDLE [--global]`, each option given once and
//! spelled in full with its value in the next word (`mem_core::memories::{refute, forget, restore}`). Any other
//! option (`--help`), a value that starts with a dash, an `=` form, a parse error, an abbreviated option or a call
//! the engine cannot answer like Python before it writes goes to `mem-py` unchanged: the decision is made before
//! the lock and the first write. The three share this file because they share the argument shape of a call that
//! names one memory.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{HandleCall, forget, refute, restore};
use mem_core::notes::{RestoreRequest, named_record, restore_record};
use mem_core::platform::sandbox;
use std::ffi::OsString;

const COMMANDS: [&str; 3] = ["refute", "forget", "restore"];

/// The handle and the options of a call this binary answers.
#[derive(Default)]
struct Words<'a> {
    handle: &'a str,
    is_global: bool,
    because: Option<&'a str>,
    approved: bool,
}

/// The words of a call; `None` for any other shape. `--because` and `--owner-approved` are options of `refute` and
/// `forget` only.
fn parse(rest: &[OsString], takes_reason: bool) -> Option<Words<'_>> {
    let mut handle = None;
    let mut words = Words::default();
    let mut given = rest.iter();
    while let Some(word) = given.next() {
        match word.to_str()? {
            "--global" => words.is_global = true,
            "--owner-approved" if takes_reason => words.approved = true,
            "--because" if takes_reason => {
                let value = given.next()?.to_str()?;
                words.because.replace(value).is_none().then_some(())?;
            }
            text if cli::is_option(text) => return None,
            text => handle.replace(text).is_none().then_some(())?,
        }
    }
    words.handle = handle?;
    Some(words)
}

/// Runs `mem refute` / `forget` / `restore` and returns its exit code; `None` when the call is not one this binary
/// answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (command, (root_arg, rest)) = COMMANDS
        .into_iter()
        .find_map(|name| cli::split_args(args, &[name]).map(|found| (name, found)))
        .or_not_mine()?;
    let words = parse(rest, command != "restore").or_unparsed(&[command], rest)?;
    let env = Env::from_process();
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let named = if command == "restore" {
        named_record(store, words.handle)
    } else {
        None
    };
    if let Some(named) = named {
        let Some(store) = store else {
            // with no store named at all, the words of every command that needs one
            return match root
                .is_none()
                .then(|| cli::store_folder_refusing(root_arg, &env))
            {
                Some(Err(refused)) => refused,
                _ => Ok(cli::refuse("no writable store; run mem init.")),
            };
        };
        let request = RestoreRequest {
            env: &env,
            cwd: &cwd,
            store,
            handle: words.handle,
            named,
        };
        return cli::answer(restore_record(&request));
    }
    let today = config::today(&env);
    let call = HandleCall {
        env: &env,
        cwd: &cwd,
        store,
        handle: words.handle,
        is_global: words.is_global,
        because: words.because,
        approved: words.approved,
        today: &today,
        sandboxed: sandbox::active(&env),
    };
    let outcome = match command {
        "refute" => refute(&call),
        "forget" => forget(&call),
        _ => restore(&call),
    };
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    #[test]
    fn a_handle_and_the_options_of_the_command_are_native() {
        let given = argv(&["--global", "a", "--because", "", "--owner-approved"]);
        let parsed = parse(&given, true).expect("native");
        assert_eq!(
            (
                parsed.handle,
                parsed.is_global,
                parsed.because,
                parsed.approved
            ),
            ("a", true, Some(""), true)
        );
        let plain = argv(&["m:a"]);
        assert_eq!(parse(&plain, false).expect("native").handle, "m:a");
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for (other, takes_reason) in [
            (vec![], true),
            (vec!["a", "b"], true),
            (vec!["a", "--because"], true),
            (vec!["a", "--because=x"], true),
            (vec!["a", "--because", "x", "--because", "y"], true),
            (vec!["a", "--becau", "x"], true),
            (vec!["a", "--because", "x"], false),
            (vec!["a", "--owner-approved"], false),
            (vec!["--", "a"], true),
            (vec!["-h"], true),
        ] {
            assert!(
                parse(&argv(&other), takes_reason).is_none(),
                "{other:?} {takes_reason}"
            );
        }
    }
}
