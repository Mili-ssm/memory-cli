//! `mem remember` for the project scope, native for `[--root ROOT] remember --kind KIND --claim CLAIM` with any of
//! `--context`, `--topic`, `--reach`, `--weight`, `--body-file PATH`, `--force`, `--owner-approved`, each at most
//! once and written apart from its value (`mem_core::memories::remember`). Everything else goes to `mem-py` unchanged,
//! decided before the first write and before standard input is read: `--global`, `--source`, `--origin`,
//! `--outcome`, `--seen-on` (sessions, the transcript pipeline, the global scope), `--short` and `--user-read`
//! (`short_problems` is a word list over Python's `str.lower`), `--until`, `--valid-until` and `--for` (dates, the
//! `--for` lifetimes), `--body-file -` (standard input), `--help`, a parse error, an abbreviated or `=` option, a
//! value that starts with `-`, and a call the engine cannot answer like Python before it writes.
//!
//! `mem __remember-text` is a hidden, test-only entry: it reads a JSON list of texts on standard input and prints,
//! for each, the file name of the claim, its words as `_same_claim` reads them and the tokens of `matching.tokenize`, whether the secret scan's screen
//! holds it and whether its characters are outside what both implementations are known to agree on (`tests/parity/test_remember_text.py`).

use crate::cli::{self, BROKEN_PIPE};
use mem_core::config::{self, Env};
use mem_core::memories::{self, Outcome, RememberCall};
use serde_json::Value as Json;
use std::ffi::OsString;
use std::io::{Read, Write};

const COMMAND: &str = "remember";
/// The command word of the hidden text entry.
pub(crate) const TEXT: &str = "__remember-text";

#[derive(Default)]
struct Options<'a> {
    kind: Option<&'a str>,
    claim: Option<&'a str>,
    context: Option<&'a str>,
    topic: Option<&'a str>,
    reach: Option<&'a str>,
    weight: Option<&'a str>,
    body_file: Option<&'a str>,
    force: bool,
    owner_approved: bool,
}

fn set<'a>(slot: &mut Option<&'a str>, value: Option<&'a OsString>) -> Option<()> {
    let value = value?.to_str().filter(|text| !text.starts_with('-'))?;
    slot.replace(value).is_none().then_some(())
}

fn flag(slot: &mut bool) -> Option<()> {
    (!std::mem::replace(slot, true)).then_some(())
}

/// The options of a call this binary answers; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Options<'_>> {
    let mut options = Options::default();
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        match word.to_str()? {
            "--kind" => set(&mut options.kind, words.next())?,
            "--claim" => set(&mut options.claim, words.next())?,
            "--context" => set(&mut options.context, words.next())?,
            "--topic" => set(&mut options.topic, words.next())?,
            "--reach" => set(&mut options.reach, words.next())?,
            "--weight" => set(&mut options.weight, words.next())?,
            "--body-file" => set(&mut options.body_file, words.next())?,
            "--force" => flag(&mut options.force)?,
            "--owner-approved" => flag(&mut options.owner_approved)?,
            _ => return None,
        }
    }
    (options.kind.is_some() && options.claim.is_some() && options.body_file != Some("-"))
        .then_some(options)
}

/// Runs `mem remember` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &[COMMAND])?;
    let options = parse(rest)?;
    let env = Env::from_process();
    if cli::deferred_to_python(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = std::env::current_dir().ok()?;
    let today = config::today(&env);
    let call = RememberCall {
        env: &env,
        cwd: &cwd,
        store,
        today: &today,
        kind: options.kind?,
        claim: options.claim?,
        context: options.context,
        topic: options.topic,
        reach: options.reach,
        weight: options.weight,
        body_file: options.body_file,
        force: options.force,
        owner_approved: options.owner_approved,
    };
    match memories::remember(&call) {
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

/// `mem __remember-text < texts.json`.
pub(crate) fn run_text() -> i32 {
    let mut input = String::new();
    let parsed = std::io::stdin()
        .read_to_string(&mut input)
        .ok()
        .and_then(|_| serde_json::from_str::<Vec<String>>(&input).ok());
    let Some(texts) = parsed else {
        eprintln!("mem: __remember-text reads a JSON list of texts");
        return 2;
    };
    let facts: Vec<Json> = texts
        .iter()
        .map(|text| {
            serde_json::json!({
                "slug": memories::slug_of(text),
                "words": memories::claim_words(text),
                "tokens": memories::tokenize(text),
                "secret": memories::may_hold_secret(&[text]),
                "uncertain": memories::uncertain(text),
            })
        })
        .collect();
    println!("{}", Json::Array(facts));
    0
}

#[cfg(test)]
mod tests {
    use super::parse;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_project_options_are_native() {
        let base = ["--kind", "lesson", "--claim", "A claim"];
        assert!(parse(&words(&base)).is_some());
        let with = |extra: &[&str]| words(&[&base[..], extra].concat());
        for good in [
            vec!["--force"],
            vec!["--topic", "api", "--weight", "light", "--reach", "general"],
            vec![
                "--context",
                "where",
                "--body-file",
                "b.md",
                "--owner-approved",
            ],
        ] {
            assert!(parse(&with(&good)).is_some(), "{good:?}");
        }
        for other in [
            vec!["--global"],
            vec!["--source", "s"],
            vec!["--origin", "web"],
            vec!["--short", "x"],
            vec!["--user-read"],
            vec!["--until", "2027-01-01"],
            vec!["--for", "3d"],
            vec!["--body-file", "-"],
            vec!["--force", "--force"],
            vec!["--topic"],
            vec!["--topic", "-x"],
            vec!["--topic=x"],
            vec!["--cl", "x"],
            vec!["-h"],
        ] {
            assert!(parse(&with(&other)).is_none(), "{other:?}");
        }
        assert!(parse(&words(&["--kind", "lesson"])).is_none());
    }
}
