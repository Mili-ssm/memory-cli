//! Mirrors `memory_cli/commands/synthesis.py` (`cmd_synthesis`, for `new`).
//!
//! `mem [--root ROOT] synthesis new --title T --topics A,B --slug S [--owner-approved]`, native with each option given
//! once, spelled in full, its value in the next word and not starting with a dash. `--summary-file`, a repeated,
//! missing, unknown or abbreviated option, a `=` form, `--help`, every other `synthesis` subcommand and every
//! refusal of Python's go to `mem-py` unchanged (`mem_core::notes::new_synthesis`): the decision is made before the
//! first write and before any input is read.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::Outcome;
use mem_core::notes::{NewSynthesisRequest, new_synthesis};
use std::ffi::OsString;

const REQUIRED: [&str; 3] = ["title", "topics", "slug"];

/// The three options by name and whether the owner approved.
struct Words<'a> {
    title: &'a str,
    topics: &'a str,
    slug: &'a str,
    approved: bool,
}

fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let (verb, options) = rest.split_first()?;
    (verb == "new").then_some(())?;
    let mut given: Vec<(&str, &str)> = Vec::new();
    let mut approved = false;
    let mut words = options.iter();
    while let Some(word) = words.next() {
        let name = word.to_str()?.strip_prefix("--")?;
        if name == "owner-approved" {
            if std::mem::replace(&mut approved, true) {
                return None;
            }
            continue;
        }
        let value = words
            .next()?
            .to_str()
            .filter(|text| !text.starts_with('-'))?;
        let fresh = REQUIRED.contains(&name) && given.iter().all(|(seen, _)| *seen != name);
        fresh.then_some(())?;
        given.push((name, value));
    }
    let find = |name: &str| {
        given
            .iter()
            .find(|(seen, _)| *seen == name)
            .map(|(_, v)| *v)
    };
    Some(Words {
        title: find("title")?,
        topics: find("topics")?,
        slug: find("slug")?,
        approved,
    })
}

/// Runs `mem synthesis new` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"])?;
    let words = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let today = config::today(&env);
    let cwd = std::env::current_dir().ok();
    let request = NewSynthesisRequest {
        env: &env,
        store: root.as_deref(),
        cwd: cwd.as_deref(),
        title: words.title,
        topics: words.topics,
        slug: words.slug,
        approved: words.approved,
        today: &today,
    };
    match new_synthesis(&request) {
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

    const CALL: [&str; 8] = [
        "new",
        "--title",
        "T",
        "--topics",
        "a",
        "--slug",
        "s",
        "--owner-approved",
    ];

    #[test]
    fn a_call_with_every_option_once_is_native() {
        let call = words(&CALL);
        let parsed = parse(&call).expect("native");
        assert_eq!((parsed.title, parsed.topics, parsed.slug), ("T", "a", "s"));
        assert!(parsed.approved);
        assert!(!parse(&words(&CALL[..7])).expect("native").approved);
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        let with = |more: &[&str]| words(&[&CALL[..7], more].concat());
        for other in [
            words(&[]),
            words(&["add", "--title", "T"]),
            words(&CALL[..5]),
            with(&["--summary-file", "x"]),
            with(&["--summary-file", "-"]),
            with(&["--slug", "again"]),
            with(&["--owner-approved", "--owner-approved"]),
            with(&["--title=x"]),
            with(&["--sl", "x"]),
            with(&["--help"]),
            with(&["extra"]),
            words(&["new", "--title", "-t", "--topics", "a", "--slug", "s"]),
            words(&["new", "--title", "T", "--topics", "a", "--slug"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
