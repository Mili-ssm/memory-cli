//! Mirrors `memory_cli/commands/memory/remember.py` (`cmd_remember`).
//!
//! `mem remember`, native for `[--root ROOT] remember --kind KIND --claim CLAIM` with any of `--context`,
//! `--topic`, `--reach`, `--weight`, `--origin`, `--outcome`, `--short`, `--seen-on`, `--until` (or `--valid-until`),
//! `--body-file PATH`, `--source` (repeated), `--global`, `--force`, `--owner-approved`, `--user-read`, each other
//! option at most once and written apart from its value (`mem_core::memories::remember`). Everything else goes to
//! `mem-py` unchanged, decided before the first write and before standard input is read: `--for` (the lifetimes of
//! `--for`), `--until` together with `--valid-until`, `--body-file -` (standard input), `--help`, a parse error,
//! an abbreviated or `=` option, a value that starts with `-`, and a call the engine cannot answer like Python
//! before it writes (a transcript origin, a session, a scan hit, the settle flag on a global write ...).

use crate::cli::{self, BROKEN_PIPE};
use mem_core::config::{self, Env};
use mem_core::memories::{self, Outcome, RememberCall, Scope};
use std::ffi::OsString;
use std::io::Write;

const COMMAND: &str = "remember";

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one switch per option of the command line"
)]
struct Options<'a> {
    kind: Option<&'a str>,
    claim: Option<&'a str>,
    context: Option<&'a str>,
    topic: Option<&'a str>,
    reach: Option<&'a str>,
    weight: Option<&'a str>,
    body_file: Option<&'a str>,
    origin: Option<&'a str>,
    short: Option<&'a str>,
    outcome: Option<&'a str>,
    seen_on: Option<&'a str>,
    /// `--until`; `--valid-until` is the same option for Python, and both together are its error.
    until: Option<&'a str>,
    sources: Vec<&'a str>,
    force: bool,
    owner_approved: bool,
    global: bool,
    user_read: bool,
}

fn set<'a>(slot: &mut Option<&'a str>, value: Option<&'a OsString>) -> Option<()> {
    let value = value?.to_str().filter(|text| !text.starts_with('-'))?;
    slot.replace(value).is_none().then_some(())
}

/// The value of an option that is typed more than once.
fn value(value: Option<&OsString>) -> Option<&str> {
    value?.to_str().filter(|text| !text.starts_with('-'))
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
            "--origin" => set(&mut options.origin, words.next())?,
            "--short" => set(&mut options.short, words.next())?,
            "--outcome" => set(&mut options.outcome, words.next())?,
            "--seen-on" => set(&mut options.seen_on, words.next())?,
            "--until" | "--valid-until" => set(&mut options.until, words.next())?,
            "--source" => options.sources.push(value(words.next())?),
            "--global" => flag(&mut options.global)?,
            "--user-read" => flag(&mut options.user_read)?,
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
        scope: if options.global {
            Scope::Global
        } else {
            Scope::Project
        },
        sources: &options.sources,
        origin: options.origin,
        short: options.short,
        user_read: options.user_read,
        outcome: options.outcome,
        seen_on: options.seen_on,
        until: options.until,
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

#[cfg(test)]
mod tests {
    use super::parse;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_options_the_engine_writes_like_python_are_native() {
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
            vec!["--global"],
            vec!["--source", "s", "--source", "t", "--origin", "web"],
            vec!["--short", "x", "--user-read"],
            vec!["--outcome", "worked", "--seen-on", "2026-12-01"],
            vec!["--until", "2027-01-01"],
            vec!["--valid-until", "2027-01-01"],
        ] {
            assert!(parse(&with(&good)).is_some(), "{good:?}");
        }
        for other in [
            vec!["--for", "3d"],
            vec!["--until", "2027-01-01", "--valid-until", "2027-01-02"],
            vec!["--until", "2027-01-01", "--until", "2027-01-02"],
            vec!["--origin", "web", "--origin", "web"],
            vec!["--global", "--global"],
            vec!["--source"],
            vec!["--source", "-x"],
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
