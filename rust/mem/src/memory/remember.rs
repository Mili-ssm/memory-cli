//! Mirrors `memory_cli/commands/memory/remember.py` (`cmd_remember`).
//!
//! `mem remember`, native for `[--root ROOT] remember --kind KIND --claim CLAIM` with any of `--context`,
//! `--topic`, `--reach`, `--weight`, `--origin`, `--outcome`, `--short`, `--seen-on`, `--until`, `--valid-until`,
//! `--for SPAN` (`<N>d`, `none`, `default`; two end flags are Python's refusal, said after the automatic link),
//! `--body-file PATH`, `--source` (repeated), `--global`, `--force`, `--owner-approved`, `--user-read`, each other
//! option at most once, its value in the next word or after `=` (`mem_core::memories::remember`). Everything else goes to
//! `mem-py` unchanged, decided before the first write: `--help`, a parse error,
//! an abbreviated option, an empty `=` value, a value that starts with `-` unless argparse certainly reads it as a
//! value (a whole negative number such as `-5`, or a word with a space, judged by `cli::is_dash_value`; `-` alone
//! is a value too; any other dash-led word goes to `mem-py`), a body on standard input (`--body-file -`) Python
//! would decode differently (read last, after every other decision; a hand-over then forwards the bytes), and a call the engine cannot answer like Python
//! before it writes (a claim a record from a transcript holds, a scan hit, the settle flag on a global write ...).

use super::settle;
use crate::cli;
use crate::cli::{Handled, OrDefer};
use crate::stdin;
use mem_core::config::{self, Env};
use mem_core::memories::{self, Outcome, RememberCall, Remembered, Scope};
use mem_core::platform::sandbox::{self, Verdict};
use mem_core::platform::text_mode;
use std::ffi::OsString;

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
    until: Option<&'a str>,
    valid_until: Option<&'a str>,
    /// `--for`.
    span: Option<&'a str>,
    sources: Vec<&'a str>,
    force: bool,
    owner_approved: bool,
    global: bool,
    user_read: bool,
}

fn set<'a>(slot: &mut Option<&'a str>, value: Option<&'a str>) -> Option<()> {
    let value = value?;
    slot.replace(value).is_none().then_some(())
}

fn flag(slot: &mut bool) -> Option<()> {
    (!std::mem::replace(slot, true)).then_some(())
}

/// An option word as argparse splits it: `--name=value` is `--name` with its value in the word (an empty one is
/// left to Python); any other word is the name alone.
fn split_word(word: &str) -> (&str, Option<&str>) {
    match word.split_once('=') {
        Some((name, value)) if name.starts_with("--") => (name, Some(value)),
        _ => (word, None),
    }
}

/// The options of a call this binary answers; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Options<'_>> {
    let mut options = Options::default();
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let (name, inline) = split_word(word.to_str()?);
        // the value is in the word after `=`, else the next word; a flag takes none
        let mut value = || match inline {
            Some(text) => Some(text).filter(|text| !text.is_empty()),
            None => words.next()?.to_str().filter(|text| {
                *text == "-" || !text.starts_with('-') || cli::is_dash_value(&[COMMAND], text)
            }),
        };
        match name {
            "--kind" => set(&mut options.kind, value())?,
            "--claim" => set(&mut options.claim, value())?,
            "--context" => set(&mut options.context, value())?,
            "--topic" => set(&mut options.topic, value())?,
            "--reach" => set(&mut options.reach, value())?,
            "--weight" => set(&mut options.weight, value())?,
            "--body-file" => set(&mut options.body_file, value())?,
            "--origin" => set(&mut options.origin, value())?,
            "--short" => set(&mut options.short, value())?,
            "--outcome" => set(&mut options.outcome, value())?,
            "--seen-on" => set(&mut options.seen_on, value())?,
            "--until" => set(&mut options.until, value())?,
            "--valid-until" => set(&mut options.valid_until, value())?,
            "--for" => set(&mut options.span, value())?,
            "--source" => options.sources.push(value()?),
            "--global" if inline.is_none() => flag(&mut options.global)?,
            "--user-read" if inline.is_none() => flag(&mut options.user_read)?,
            "--force" if inline.is_none() => flag(&mut options.force)?,
            "--owner-approved" if inline.is_none() => flag(&mut options.owner_approved)?,
            _ => return None,
        }
    }
    Some(options)
}

/// Runs `mem remember` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &[COMMAND]).or_not_mine()?;
    let options = parse(rest).or_unparsed(&[COMMAND], rest)?;
    // Python's parser refuses a call without `--kind` or `--claim` (exit 2) before anything else.
    let (Some(kind), Some(claim)) = (options.kind, options.claim) else {
        return cli::byte_exact("a missing required option argparse words");
    };
    let env = Env::from_process();
    // Python's refusal (`--body-file` outside the readable folders) comes once its parser accepted the line, which
    // this binary has not checked yet: Python answers a refused call
    if let Some(path) = options.body_file
        && sandbox::active(&env)
    {
        let cwd = cli::current_dir()?;
        if sandbox::refusal(COMMAND, &[("body_file", path)], &env, &cwd) != Verdict::Allowed {
            return cli::unported("a sandbox refusal this port does not decide");
        }
    }
    let root = cli::resolve_store(root_arg, &env)?;
    let store = root.as_deref().filter(|folder| folder.is_dir());
    let cwd = cli::current_dir()?;
    let today = config::today(&env);
    let call = RememberCall {
        env: &env,
        sandboxed: sandbox::active(&env),
        cwd: &cwd,
        store,
        today: &today,
        kind,
        claim,
        context: options.context,
        topic: options.topic,
        reach: options.reach,
        weight: options.weight,
        body_file: options.body_file,
        stdin: &|| stdin::python_text(stdin::read_all()?, &env),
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
        valid_until: options.valid_until,
        span: options.span,
    };
    let remembered = memories::remember(&call);
    let settle_check = remembered.settle_check;
    let handled = answer(remembered, &mut |lines| text_mode::write_stderr(lines));
    if settle_check {
        settle::start::if_due(&env, store, &today);
    }
    handled
}

/// Prints what `remember` answered. The lines of an automatic link go on standard error first, then the rest of
/// the answer; a hand-over to Python prints them before it returns, because Python finds the project linked
/// and prints nothing about the link. `say` writes to standard error.
fn answer(remembered: Remembered, say: &mut dyn FnMut(&str)) -> Handled {
    let Remembered {
        outcome, announced, ..
    } = remembered;
    match outcome {
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => cli::answer(Outcome::Done {
            stdout,
            stderr: announced + &stderr,
            code,
        }),
        Outcome::Defer(why) => {
            if !announced.is_empty() {
                say(&announced);
            }
            Err(why)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{answer, parse};
    use crate::cli::argv;
    use mem_core::memories::{Outcome, Remembered};

    #[test]
    fn a_hand_over_after_a_link_prints_its_lines_first_and_one_before_it_prints_none() {
        let handed = |announced: &str| Remembered {
            outcome: Outcome::unported("a reason"),
            announced: announced.to_owned(),
            settle_check: false,
        };
        let mut said = Vec::new();
        let result = answer(handed("mem: linked\n"), &mut |text| {
            said.push(text.to_owned());
        });
        assert!(result.is_err());
        assert_eq!(said, ["mem: linked\n"]);
        said.clear();
        assert!(answer(handed(""), &mut |text| said.push(text.to_owned())).is_err());
        assert_eq!(said.len(), 0);
    }

    #[test]
    fn only_the_options_the_engine_writes_like_python_are_native() {
        let base = ["--kind", "lesson", "--claim", "A claim"];
        assert!(parse(&argv(&base)).is_some());
        let with = |extra: &[&str]| argv(&[&base[..], extra].concat());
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
            vec!["--for", "3d"],
            vec!["--for=none", "--until=2027-01-01"],
            vec!["--until", "2027-01-01", "--valid-until", "2027-01-02"],
            vec!["--topic=x", "--source=a", "--weight=light"],
            vec!["--topic=-x", "--source=-a"],
            vec!["--topic", "-5", "--context", "-a b"],
            vec!["--body-file", "-"],
        ] {
            assert!(parse(&with(&good)).is_some(), "{good:?}");
        }
        for other in [
            vec!["--for", "3d", "--for", "4d"],
            vec!["--until", "2027-01-01", "--until", "2027-01-02"],
            vec!["--for"],
            vec!["--for="],
            vec!["--origin", "web", "--origin", "web"],
            vec!["--global", "--global"],
            vec!["--source"],
            vec!["--source", "-x"],
            vec!["--topic", "-5x"],
            vec!["--topic", "-h x"],
            vec!["--force", "--force"],
            vec!["--topic"],
            vec!["--topic", "-x"],
            vec!["--topic="],
            vec!["--global=1"],
            vec!["--cl=x"],
            vec!["--cl", "x"],
            vec!["-h"],
        ] {
            assert!(parse(&with(&other)).is_none(), "{other:?}");
        }
        // A missing `--claim` parses: `run` hands it over as argparse's byte-exact refusal.
        assert!(parse(&argv(&["--kind", "lesson"])).is_some_and(|options| options.claim.is_none()));
    }
}
