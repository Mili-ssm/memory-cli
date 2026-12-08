//! Mirrors `memory_cli/commands/split.py` (`cmd_split`), for the forms that only read.
//!
//! `mem [--root ROOT] synthesis split --status` and `synthesis split --candidate PART TOPIC` are native, spelled in
//! full with their words not starting with a dash. `--preview`, `--apply`, `--undo`, `--recover`, `--group`, a
//! `=` form, an abbreviation, `--help`, every other shape and every refusal of Python's go to `mem-py` unchanged
//! (`mem_core::notes::{split_status, split_candidate}`): neither form writes, so the decision costs nothing.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::files;
use mem_core::memories::Outcome;
use mem_core::notes::{split_candidate, split_status};
use std::ffi::OsString;

/// What the words after `synthesis split` ask for.
enum Call<'a> {
    Status,
    Candidate { part: &'a str, topic: &'a str },
}

fn parse(rest: &[OsString]) -> Option<Call<'_>> {
    let words: Vec<&str> = rest.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
    match words.as_slice() {
        ["--status"] => Some(Call::Status),
        ["--candidate", part, topic] if !part.starts_with('-') && !topic.starts_with('-') => {
            Some(Call::Candidate { part, topic })
        }
        _ => None,
    }
}

/// Runs the read forms of `mem synthesis split` and returns the exit code; `None` when the call is not one this
/// binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"])?;
    let (verb, rest) = rest.split_first()?;
    if verb != "split" {
        return None;
    }
    let call = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()??;
    if !files::is_dir(&root) {
        return None;
    }
    let outcome = match call {
        Call::Status => split_status(&root),
        Call::Candidate { part, topic } => split_candidate(&root, part, topic),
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
    use super::{Call, parse};
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_two_read_forms_are_native() {
        assert!(matches!(parse(&words(&["--status"])), Some(Call::Status)));
        let call = words(&["--candidate", "s:a#b", "topic"]);
        assert!(matches!(
            parse(&call),
            Some(Call::Candidate {
                part: "s:a#b",
                topic: "topic"
            })
        ));
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            words(&[]),
            words(&["--status", "--status"]),
            words(&["--stat"]),
            words(&["--status=1"]),
            words(&["--candidate", "s:a#b"]),
            words(&["--candidate", "-s", "t"]),
            words(&["--candidate", "s:a#b", "-t"]),
            words(&["--candidate=s:a#b", "t"]),
            words(&["--preview", "p.json"]),
            words(&["--apply", "p.json"]),
            words(&["--recover"]),
            words(&["--status", "--group", "x"]),
            words(&["--help"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
