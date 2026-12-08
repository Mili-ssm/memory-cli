//! Mirrors `memory_cli/commands/integrate.py` (`_integrate`), for the form that only reads.
//!
//! `mem [--root ROOT] synthesis integrate --candidates` is native, spelled in full and with no other word. A rows
//! file, `--recover`, `--group`, `--expect-notes`, a `=` form, an abbreviation, `--help` and every store this port
//! reads differently go to `mem-py` unchanged (`mem_core::notes::integrate_candidates`): the form writes nothing, so
//! the decision costs nothing.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::memories::Outcome;
use mem_core::notes::integrate_candidates;
use std::ffi::OsString;

/// Whether the words after `synthesis` are exactly `integrate --candidates`.
fn is_candidates(rest: &[OsString]) -> bool {
    matches!(rest, [verb, flag] if verb == "integrate" && flag == "--candidates")
}

/// Runs `mem synthesis integrate --candidates` and returns the exit code; `None` when the call is not one this
/// binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"])?;
    if !is_candidates(rest) {
        return None;
    }
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !files::is_dir(&root) {
        return None;
    }
    match integrate_candidates(&root) {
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
    use super::is_candidates;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_bare_listing_is_native() {
        assert!(is_candidates(&words(&["integrate", "--candidates"])));
        for other in [
            words(&["integrate"]),
            words(&["integrate", "--candidate"]),
            words(&["integrate", "--candidates=1"]),
            words(&["integrate", "--candidates", "--group", "g"]),
            words(&["integrate", "--candidates", "rows.txt"]),
            words(&["integrate", "--recover"]),
            words(&["integrate", "--help"]),
            words(&["split", "--status"]),
        ] {
            assert!(!is_candidates(&other), "{other:?}");
        }
    }
}
