//! Mirrors `memory_cli/commands/admin.py` (`cmd_terms`).
//!
//! `mem terms list` and `mem terms add TERM [--soft]`, native with `--soft` spelled in full and the term a word
//! that does not start with a dash. `--root`, `remove`, `--kind`, `=` forms, abbreviations, `--help` and every other
//! shape go to `mem-py` unchanged, as does what `mem_core::memories::terms_command` cannot say like Python.

use crate::cli;
use mem_core::config::Env;
use mem_core::memories::{Outcome, TermsRequest, terms_command};
use std::ffi::OsString;

/// The request of the call; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<TermsRequest<'_>> {
    let (sub, options) = rest.split_first()?;
    match sub.to_str()? {
        "list" if options.is_empty() => Some(TermsRequest::List),
        "add" => {
            let (mut term, mut soft) = (None, false);
            for word in options {
                match word.to_str()? {
                    "--soft" if !soft => soft = true,
                    text if text.starts_with('-') => return None,
                    text => term.replace(text).is_none().then_some(())?,
                }
            }
            Some(TermsRequest::Add { term: term?, soft })
        }
        _ => None,
    }
}

/// Runs `mem terms` and returns its exit code; `None` when the call is not one this binary answers.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (None, rest) = cli::split_args(args, &["terms"])? else {
        return None;
    };
    let request = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    match terms_command(&env, &request) {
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
    use mem_core::memories::TermsRequest;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn list_and_add_are_native() {
        assert!(matches!(parse(&words(&["list"])), Some(TermsRequest::List)));
        assert!(matches!(
            parse(&words(&["add", "--soft", "x y"])),
            Some(TermsRequest::Add {
                term: "x y",
                soft: true
            })
        ));
        assert!(matches!(
            parse(&words(&["add", "x"])),
            Some(TermsRequest::Add {
                term: "x",
                soft: false
            })
        ));
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            vec![],
            vec!["list", "x"],
            vec!["remove", "x"],
            vec!["add"],
            vec!["add", "a", "b"],
            vec!["add", "x", "--kind", "note"],
            vec!["add", "x", "--soft", "--soft"],
            vec!["add", "x", "--sof"],
            vec!["add", "--", "x"],
            vec!["add", "-x"],
        ] {
            assert!(parse(&words(&other)).is_none(), "{other:?}");
        }
    }
}
