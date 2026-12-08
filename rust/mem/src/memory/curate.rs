//! Mirrors `memory_cli/commands/curate.py` (`cmd_curate`).
//!
//! `mem curate`, native for `[--root ROOT] curate [--project | --global]`: the read-only curation queue
//! (`mem_core::memories::curate`). Every other form (`--done`, `--notes`, `--new-since`, `apply`, `--safe`,
//! `--from`, both scopes at once, an `=` form, an abbreviation, `--help`, a parse error) goes to `mem-py`
//! unchanged, and so does a queue this port does not word like Python.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::{CurateCall, CurateOnly, Outcome, curate};
use std::ffi::OsString;

/// The scopes the words ask for; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<CurateOnly> {
    match rest {
        [] => Some(CurateOnly::Both),
        [word] => match word.to_str()? {
            "--project" => Some(CurateOnly::Project),
            "--global" => Some(CurateOnly::Global),
            _ => None,
        },
        _ => None,
    }
}

/// Runs `mem curate` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["curate"])?;
    let only = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = std::env::current_dir().ok()?;
    let today = config::today(&env);
    let call = CurateCall {
        env: &env,
        cwd: &cwd,
        store,
        only,
        today: &today,
    };
    match curate(&call) {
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
    use mem_core::memories::CurateOnly;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_scope_words_are_native() {
        assert_eq!(parse(&words(&[])), Some(CurateOnly::Both));
        assert_eq!(parse(&words(&["--project"])), Some(CurateOnly::Project));
        assert_eq!(parse(&words(&["--global"])), Some(CurateOnly::Global));
        for other in [
            vec!["--done"],
            vec!["--notes"],
            vec!["apply"],
            vec!["--proj"],
            vec!["--project", "--global"],
            vec!["--project=1"],
            vec!["--all"],
        ] {
            assert_eq!(parse(&words(&other)), None, "{other:?}");
        }
    }
}
