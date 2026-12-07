//! Mirrors `memory_cli/commands/memory/marks.py` (`cmd_refute`, `cmd_forget`) and `moves.py` (`cmd_restore`).
//!
//! `mem refute`, `mem forget` and `mem restore`, native for `[--root ROOT] refute|forget HANDLE [--global]
//! [--because TEXT] [--owner-approved]` and `[--root ROOT] restore HANDLE [--global]`, each option given once and
//! spelled in full with its value in the next word (`mem_core::memories::{refute, forget, restore}`). Any other
//! option (`--help`), a value that starts with a dash, an `=` form, a parse error, an abbreviated option or a call
//! the engine cannot answer like Python before it writes goes to `mem-py` unchanged: the decision is made before
//! the lock and the first write. The three share this file because they share the argument shape of a call that
//! names one memory.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::{HandleCall, Outcome, forget, refute, restore};
use mem_core::notes::{Resolved, resolve_note};
use std::ffi::OsString;
use std::path::Path;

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
                let value = given
                    .next()?
                    .to_str()
                    .filter(|text| !text.starts_with('-'))?;
                words.because.replace(value).is_none().then_some(())?;
            }
            text if text.starts_with('-') => return None,
            text => handle.replace(text).is_none().then_some(())?,
        }
    }
    words.handle = handle?;
    Some(words)
}

/// `cmd_restore` hands a synthesis and a note of the store to their own restore: a handle with `s:`, or a bare one
/// (no `m:`) that names a note.
fn names_other_record(handle: &str, store: Option<&Path>) -> bool {
    if handle.starts_with("s:") {
        return true;
    }
    !handle.starts_with("m:")
        && store.is_some_and(|store| matches!(resolve_note(store, handle, true), Resolved::One(..)))
}

/// Runs `mem refute` / `forget` / `restore` and returns its exit code; `None` when the call is not one this binary
/// answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (command, (root_arg, rest)) = COMMANDS
        .into_iter()
        .find_map(|name| cli::split_args(args, &[name]).map(|found| (name, found)))?;
    let words = parse(rest, command != "restore")?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    if command == "restore" && names_other_record(words.handle, store) {
        return None;
    }
    let cwd = std::env::current_dir().ok()?;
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
    };
    let outcome = match command {
        "refute" => refute(&call),
        "forget" => forget(&call),
        _ => restore(&call),
    };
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
    use super::parse;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_handle_and_the_options_of_the_command_are_native() {
        let given = words(&["--global", "a", "--because", "", "--owner-approved"]);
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
        let plain = words(&["m:a"]);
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
            (vec!["a", "--because", "-x"], true),
            (vec!["a", "--becau", "x"], true),
            (vec!["a", "--because", "x"], false),
            (vec!["a", "--owner-approved"], false),
            (vec!["--", "a"], true),
            (vec!["-h"], true),
        ] {
            assert!(
                parse(&words(&other), takes_reason).is_none(),
                "{other:?} {takes_reason}"
            );
        }
    }
}
