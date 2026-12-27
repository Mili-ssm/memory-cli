//! Mirrors `memory_cli/commands/memory/pairs.py` (`cmd_distinct`, `cmd_supersede`, `cmd_merge`).
//!
//! `mem distinct`, `mem supersede` and `mem merge`, native for `[--root ROOT] distinct|supersede A B [--global]`
//! and `[--root ROOT] merge KEEP DROP [--force] [--global]`, the flags spelled in full
//! (`mem_core::memories::{distinct, supersede, merge}`; `distinct` decides when a handle may be a note). Any other option (`--help`), an `=` form, an abbreviated
//! option or a call the engine cannot answer like Python before it writes goes to `mem-py` unchanged: the decision
//! is made before the lock and the first write. The three share this file because they share the argument shape of
//! a call that names two memories.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::memories::{HandleCall, Outcome, distinct, merge, supersede};
use mem_core::notes::{DistinctRequest, distinct_notes};
use mem_core::platform::sandbox;
use std::ffi::OsString;
use std::path::Path;

const COMMANDS: [&str; 3] = ["distinct", "supersede", "merge"];

/// The two handles and the flags of a call; `None` for any other shape.
struct Words<'a> {
    first: &'a str,
    second: &'a str,
    force: bool,
    is_global: bool,
}

/// The words of a call; `--force` is an option of `merge` only.
fn parse(rest: &[OsString], takes_force: bool) -> Option<Words<'_>> {
    let (mut force, mut is_global) = (false, false);
    let mut handles = Vec::new();
    for word in rest {
        match word.to_str()? {
            "--global" => is_global = true,
            "--force" if takes_force => force = true,
            text if cli::is_option(text) => return None,
            text => handles.push(text),
        }
    }
    let [first, second] = handles[..] else {
        return None;
    };
    Some(Words {
        first,
        second,
        force,
        is_global,
    })
}

/// `mem distinct` when the two names are notes of the store.
fn of_notes(env: &Env, cwd: &Path, store: Option<&Path>, names: (&str, &str)) -> Option<Outcome> {
    distinct_notes(&DistinctRequest {
        env,
        store: store?,
        cwd: Some(cwd),
        names,
        new_group: &cli::new_group,
    })
}

/// Runs `mem distinct` / `supersede` / `merge` and returns its exit code; `None` when the call is not one this
/// binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (command, (root_arg, rest)) = COMMANDS
        .into_iter()
        .find_map(|name| cli::split_args(args, &[name]).map(|found| (name, found)))
        .or_not_mine()?;
    let words = parse(rest, command == "merge").or_unparsed(&[command], rest)?;
    let env = Env::from_process();
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let today = config::today(&env);
    let call = HandleCall {
        env: &env,
        cwd: &cwd,
        store,
        handle: words.first,
        is_global: words.is_global,
        because: None,
        approved: false,
        today: &today,
        sandboxed: sandbox::active(&env),
    };
    let outcome = match command {
        "distinct" => of_notes(&env, &cwd, store, (words.first, words.second))
            .unwrap_or_else(|| distinct(&call, words.second)),
        "supersede" => supersede(&call, words.second),
        "merge" => merge(&call, words.second, words.force),
        _ => return cli::unported("a command this port does not answer"),
    };
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    #[test]
    fn two_handles_and_the_flags_in_any_order_are_native() {
        let given = argv(&["--global", "m:a", "--force", "b"]);
        let parsed = parse(&given, true).expect("native");
        assert_eq!(
            (parsed.first, parsed.second, parsed.force, parsed.is_global),
            ("m:a", "b", true, true)
        );
        let plain = argv(&["--global", "m:a", "b"]);
        let parsed = parse(&plain, false).expect("native");
        assert_eq!(
            (parsed.first, parsed.second, parsed.force, parsed.is_global),
            ("m:a", "b", false, true)
        );
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for (other, takes_force) in [
            (vec![], false),
            (vec!["a"], false),
            (vec!["a", "b", "c"], false),
            (vec!["a", "b", "--force"], false),
            (vec!["a", "b", "--global=1"], false),
            (vec!["a", "b", "--glob"], false),
            (vec!["a", "b", "--globa"], false),
            (vec!["a", "b", "--because", "x"], false),
            (vec!["--", "a", "b"], false),
            (vec!["-h"], false),
            (vec![], true),
            (vec!["a"], true),
            (vec!["a", "b", "c"], true),
            (vec!["a", "b", "--force=1"], true),
            (vec!["a", "b", "--forc"], true),
            (vec!["a", "b", "--because", "x"], true),
            (vec!["--", "a", "b"], true),
            (vec!["-h"], true),
        ] {
            assert!(
                parse(&argv(&other), takes_force).is_none(),
                "{other:?} {takes_force}"
            );
        }
    }
}
