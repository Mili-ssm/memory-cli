//! Mirrors `memory_cli/commands/memory/pairs.py` (`cmd_triage`).
//!
//! `mem triage hold|accept|reject`, native for `[--root ROOT] triage hold HANDLE [--because TEXT]` and
//! `[--root ROOT] triage accept HANDLE [--project-scope]` and `[--root ROOT] triage reject HANDLE`, each option given once and spelled in full with
//! its value in the next word (`mem_core::memories::triage`). Any other option (`--help`, `--global`), a value that
//! starts with a dash, an `=` form, a parse error, an abbreviated option or a call the engine cannot answer like
//! Python before it writes (a reject that would unlink project records) goes to `mem-py` unchanged: the decision is
//! made before the lock and the first write.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::{HandleCall, Outcome, TriageVerb, triage};
use std::ffi::OsString;

/// The verb, the handle and the options of a call this binary answers.
struct Words<'a> {
    verb: TriageVerb,
    handle: &'a str,
    because: Option<&'a str>,
    project_scope: bool,
}

/// The words after `triage`; `None` for any other shape. `--because` is an option of `hold`, `--project-scope` of
/// `accept`.
fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let (verb, rest) = rest.split_first()?;
    let verb = match verb.to_str()? {
        "hold" => TriageVerb::Hold,
        "accept" => TriageVerb::Accept,
        "reject" => TriageVerb::Reject,
        _ => return None,
    };
    let mut handle = None;
    let mut words = Words {
        verb,
        handle: "",
        because: None,
        project_scope: false,
    };
    let mut given = rest.iter();
    while let Some(word) = given.next() {
        match word.to_str()? {
            "--because" if verb == TriageVerb::Hold => {
                let value = given
                    .next()?
                    .to_str()
                    .filter(|text| !text.starts_with('-'))?;
                words.because.replace(value).is_none().then_some(())?;
            }
            "--project-scope" if verb == TriageVerb::Accept => words.project_scope = true,
            text if text.starts_with('-') => return None,
            text => handle.replace(text).is_none().then_some(())?,
        }
    }
    words.handle = handle?;
    Some(words)
}

/// Runs `mem triage` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["triage"])?;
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
        handle: words.handle,
        is_global: !words.project_scope,
        because: words.because,
        approved: false,
        today: &today,
    };
    match triage(words.verb, &call) {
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
    fn each_verb_takes_its_own_options() {
        let hold = words(&["hold", "m:a", "--because", "why"]);
        assert_eq!(parse(&hold).expect("native").because, Some("why"));
        let accept = words(&["accept", "--project-scope", "a"]);
        let parsed = parse(&accept).expect("native");
        assert_eq!((parsed.handle, parsed.project_scope), ("a", true));
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for other in [
            vec![],
            vec!["hold"],
            vec!["bogus", "a"],
            vec!["hol", "a"],
            vec!["hold", "a", "--project-scope"],
            vec!["accept", "a", "--because", "x"],
            vec!["hold", "a", "--because"],
            vec!["hold", "a", "--because", "-x"],
            vec!["hold", "a", "--because=x"],
            vec!["hold", "a", "--because", "x", "--because", "y"],
            vec!["accept", "a", "--global"],
            vec!["reject", "a", "--project-scope"],
            vec!["accept", "a", "b"],
            vec!["reject", "-h"],
        ] {
            assert!(parse(&words(&other)).is_none(), "{other:?}");
        }
    }
}
