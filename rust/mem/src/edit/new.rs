//! Mirrors `memory_cli/commands/edit.py` (`cmd_new`).
//!
//! `mem [--root ROOT] new TYPE OPTIONS`, native for `literature`, `knowledge` and `research` with every option the
//! type requires given once, spelled in full, its value in the next word and not starting with a dash, plus
//! `--owner-approved`. `--body-file`, `--part-of`, a choice outside the parser's list, a repeated, missing, unknown
//! or abbreviated option, a `=` form, `--help` and every refusal of Python's go to `mem-py` unchanged
//! (`mem_core::notes::new_note`): the decision is made before the first write and before any input is read.

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::Outcome;
use mem_core::notes::{NewRequest, new_note};
use std::ffi::OsString;

const LEVELS: [&str; 6] = [
    "basic",
    "beginner",
    "intermediate",
    "advanced",
    "expert",
    "niche",
];
const KINDS: [&str; 7] = ["paper", "book", "article", "web", "talk", "repo", "dataset"];
const CONFIDENCE: [&str; 3] = ["high", "medium", "low"];
const ORIGINS: [&str; 3] = ["literature", "research", "experience"];

/// The options a type requires, and the list of values an option may take (none: any text).
fn required(kind: &str) -> Option<&'static [&'static str]> {
    match kind {
        "literature" => Some(&[
            "title", "author", "year", "kind", "level", "url", "topics", "slug",
        ]),
        "knowledge" => Some(&["slug", "claim", "topics", "confidence", "level", "origin"]),
        "research" => Some(&["slug", "title", "question", "topics"]),
        _ => None,
    }
}

fn choices(option: &str) -> Option<&'static [&'static str]> {
    match option {
        "kind" => Some(&KINDS),
        "level" => Some(&LEVELS),
        "confidence" => Some(&CONFIDENCE),
        "origin" => Some(&ORIGINS),
        _ => None,
    }
}

/// The type, the options by name and whether the owner approved; `None` for any other shape.
struct Words<'a> {
    kind: &'a str,
    fields: Vec<(&'a str, &'a str)>,
    approved: bool,
}

fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let (kind, options) = rest.split_first()?;
    let kind = kind.to_str()?;
    let wanted = required(kind)?;
    let mut words = Words {
        kind,
        fields: Vec::new(),
        approved: false,
    };
    let mut given = options.iter();
    while let Some(word) = given.next() {
        let name = word.to_str()?.strip_prefix("--")?;
        if name == "owner-approved" {
            if std::mem::replace(&mut words.approved, true) {
                return None;
            }
            continue;
        }
        let value = given
            .next()?
            .to_str()
            .filter(|text| !text.starts_with('-'))?;
        let known = wanted.contains(&name) && words.fields.iter().all(|(seen, _)| *seen != name);
        let allowed = choices(name).is_none_or(|list| list.contains(&value));
        (known && allowed).then_some(())?;
        words.fields.push((name, value));
    }
    (words.fields.len() == wanted.len()).then_some(words)
}

/// Runs `mem new` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["new"])?;
    let words = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let today = config::today(&env);
    let request = NewRequest {
        env: &env,
        store: root.as_deref(),
        kind: words.kind,
        fields: &words.fields,
        approved: words.approved,
        today: &today,
    };
    match new_note(&request) {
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

    const RESEARCH: [&str; 9] = [
        "research",
        "--slug",
        "s",
        "--title",
        "t",
        "--question",
        "q",
        "--topics",
        "a",
    ];

    #[test]
    fn a_call_with_every_required_option_once_is_native() {
        let call = words(&RESEARCH);
        let parsed = parse(&call).expect("native");
        assert_eq!(parsed.kind, "research");
        assert_eq!(parsed.fields.len(), 4);
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        let with = |more: &[&str]| words(&[&RESEARCH[..], more].concat());
        for other in [
            words(&[]),
            words(&["other"]),
            words(&RESEARCH[..8]),
            with(&["--body-file", "x"]),
            with(&["--part-of", "x"]),
            with(&["--slug", "again"]),
            with(&["--owner-approved", "--owner-approved"]),
            with(&["--year", "2020"]),
            with(&["--title=x"]),
            words(&[
                "research",
                "--slug",
                "-x",
                "--title",
                "t",
                "--question",
                "q",
                "--topics",
                "a",
            ]),
            words(&[
                "knowledge",
                "--slug",
                "s",
                "--claim",
                "c",
                "--topics",
                "a",
                "--confidence",
                "sure",
                "--level",
                "basic",
                "--origin",
                "research",
            ]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
