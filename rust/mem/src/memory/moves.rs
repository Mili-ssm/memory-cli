//! Mirrors `memory_cli/commands/memory/moves.py` (`cmd_move`).
//!
//! `mem move`, native for `[--root ROOT] move HANDLE --to TARGET`, each option given once and spelled in full with
//! its value in the next word, the target being `parent` or a registered child project by its name or its path
//! (`mem_core::memories::move_memory`). Any other option (`--help`), a value that starts with a dash, an `=` form,
//! a parse error, an abbreviated option or a call the engine cannot answer like Python before it writes goes to
//! `mem-py` unchanged: the decision is made before the lock and the first write.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::{HandleCall, Outcome, move_memory};
use std::ffi::OsString;

/// The handle and the target of a call; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<(&str, &str)> {
    let (mut handle, mut to) = (None, None);
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        match word.to_str()? {
            "--to" => {
                let value = words.next()?.to_str().filter(|v| !v.starts_with('-'))?;
                to.replace(value).is_none().then_some(())?;
            }
            text if text.starts_with('-') => return None,
            text => handle.replace(text).is_none().then_some(())?,
        }
    }
    Some((handle?, to?))
}

/// Runs `mem move` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["move"])?;
    let (handle, to) = parse(rest)?;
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
        handle,
        is_global: false,
        because: None,
        approved: false,
        today: &today,
    };
    match move_memory(&call, to) {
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
    fn a_handle_and_a_target_in_either_order_are_native() {
        assert_eq!(
            parse(&words(&["m:a", "--to", "parent"])),
            Some(("m:a", "parent"))
        );
        assert_eq!(parse(&words(&["--to", "c/d", "a"])), Some(("a", "c/d")));
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            vec![],
            vec!["a"],
            vec!["--to", "parent"],
            vec!["a", "b", "--to", "parent"],
            vec!["a", "--to"],
            vec!["a", "--to=parent"],
            vec!["a", "--to", "parent", "--to", "x"],
            vec!["a", "--to", "-x"],
            vec!["a", "--t", "parent"],
            vec!["a", "--to", "parent", "--global"],
            vec!["-h"],
        ] {
            assert!(parse(&words(&other)).is_none(), "{other:?}");
        }
    }
}
