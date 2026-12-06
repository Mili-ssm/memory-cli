//! `mem confirm` and `mem observe`, native for `[--root ROOT] confirm|observe HANDLE [--global]`: count one more
//! observation of a memory (`mem_core::memories::confirm`). Any other option (`--until`, `--for`, `--source`,
//! `--note`, `--outcome`, `--seen-on`, `--by-owner`, `--help`), a parse error, an abbreviated option or a call the
//! engine cannot answer like Python before it writes goes to `mem-py` unchanged: the decision is made before the
//! first write, so the Python engine runs the command from the start.

use crate::cli::{self, BROKEN_PIPE};
use mem_core::config::{self, Env};
use mem_core::memories::{Call, Outcome, confirm};
use std::ffi::OsString;
use std::io::Write;

const COMMANDS: [&str; 2] = ["confirm", "observe"];

/// The handle and whether `--global` was given; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<(&str, bool)> {
    let mut handle = None;
    let mut is_global = false;
    for word in rest {
        let word = word.to_str()?;
        if word == "--global" {
            is_global = true;
        } else if word.starts_with('-') || handle.replace(word).is_some() {
            return None;
        }
    }
    Some((handle?, is_global))
}

/// Runs `mem confirm` / `mem observe` and returns its exit code; `None` when the call is not one this binary
/// answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (command, (root_arg, rest)) = COMMANDS
        .into_iter()
        .find_map(|name| cli::split_args(args, &[name]).map(|found| (name, found)))?;
    let (handle, is_global) = parse(rest)?;
    let env = Env::from_process();
    if cli::deferred_to_python(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = std::env::current_dir().ok()?;
    let today = config::today(&env);
    let call = Call {
        env: &env,
        cwd: &cwd,
        store,
        command,
        handle,
        is_global,
        today: &today,
    };
    match confirm(&call) {
        Outcome::Defer(_) => None,
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => {
            let mut out = std::io::stdout().lock();
            if out
                .write_all(stdout.as_bytes())
                .and_then(|()| out.flush())
                .is_err()
            {
                return Some(BROKEN_PIPE);
            }
            let _ = std::io::stderr().lock().write_all(stderr.as_bytes());
            Some(code)
        }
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
    fn only_a_handle_and_global_are_native() {
        assert_eq!(parse(&words(&["m:a"])), Some(("m:a", false)));
        assert_eq!(parse(&words(&["--global", "a"])), Some(("a", true)));
        assert_eq!(parse(&words(&["a", "--global"])), Some(("a", true)));
        for other in [
            vec![],
            vec!["a", "b"],
            vec!["a", "--until", "2026-01-01"],
            vec!["a", "--for=3d"],
            vec!["a", "--glob"],
            vec!["--", "a"],
            vec!["-h"],
            vec!["-1"],
        ] {
            assert_eq!(parse(&words(&other)), None, "{other:?}");
        }
    }
}
