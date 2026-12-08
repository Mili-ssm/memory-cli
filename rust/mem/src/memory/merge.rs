//! Mirrors `memory_cli/commands/memory/pairs.py` (`cmd_merge`).
//!
//! `mem merge`, native for `[--root ROOT] merge KEEP DROP [--force] [--global]`, the flags spelled in full
//! (`mem_core::memories::merge`). Any other option (`--help`), an `=` form, an abbreviated option or a call the
//! engine cannot answer like Python before it writes goes to `mem-py` unchanged: the decision is made before the
//! lock and the first write.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::{HandleCall, Outcome, merge};
use std::ffi::OsString;

/// The two handles and the flags of a call; `None` for any other shape.
struct Words<'a> {
    keep: &'a str,
    drop: &'a str,
    force: bool,
    is_global: bool,
}

fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let (mut force, mut is_global) = (false, false);
    let mut handles = Vec::new();
    for word in rest {
        match word.to_str()? {
            "--force" => force = true,
            "--global" => is_global = true,
            text if text.starts_with('-') => return None,
            text => handles.push(text),
        }
    }
    let [keep, drop] = handles[..] else {
        return None;
    };
    Some(Words {
        keep,
        drop,
        force,
        is_global,
    })
}

/// Runs `mem merge` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["merge"])?;
    let words = parse(rest)?;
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
        handle: words.keep,
        is_global: words.is_global,
        because: None,
        approved: false,
        today: &today,
    };
    match merge(&call, words.drop, words.force) {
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
    fn two_handles_and_the_flags_in_any_order_are_native() {
        let given = words(&["--global", "m:a", "--force", "b"]);
        let parsed = parse(&given).expect("native");
        assert_eq!(
            (parsed.keep, parsed.drop, parsed.force, parsed.is_global),
            ("m:a", "b", true, true)
        );
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            vec![],
            vec!["a"],
            vec!["a", "b", "c"],
            vec!["a", "b", "--force=1"],
            vec!["a", "b", "--forc"],
            vec!["a", "b", "--because", "x"],
            vec!["--", "a", "b"],
            vec!["-h"],
        ] {
            assert!(parse(&words(&other)).is_none(), "{other:?}");
        }
    }
}
