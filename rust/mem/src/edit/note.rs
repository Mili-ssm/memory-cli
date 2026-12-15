//! Mirrors `memory_cli/commands/edit.py` (`cmd_note_mark`).
//!
//! `mem [--root ROOT] note confirm NOTE --fact TEXT --source URL --quote TEXT [--owner-approved]` and
//! `mem [--root ROOT] note dispute NOTE (--fact TEXT --source URL --quote TEXT | --clear) [--owner-approved]`: one
//! word for the note, each option at most once, spelled in full, with its value in the next word (a text that does
//! not start with a dash), the options and the note in any order. `--help` and `-h`, a missing or a repeated
//! option, `--clear` with texts, an abbreviation, a `=` form and every refusal of Python's that this port does not
//! word go to `mem-py` unchanged (`mem_core::notes::mark_note`): the decision is made before the first write. The
//! text of an argparse usage error is Python's on every system.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::notes::{MarkRequest, MarkVerb, mark_note};
use std::ffi::OsString;

/// The words and options of a call.
#[derive(Debug, PartialEq, Eq)]
struct Words<'a> {
    verb: MarkVerb,
    note: &'a str,
    /// `--fact`, `--source`, `--quote`; `None` for `--clear`.
    texts: Option<(&'a str, &'a str, &'a str)>,
    approved: bool,
}

/// The value of an option: the next word, a text that does not start with a dash, for an option not given yet.
fn value<'a>(given: &mut std::slice::Iter<'a, OsString>, slot: &mut Option<&'a str>) -> Option<()> {
    let next = given.next()?.to_str()?;
    (slot.is_none() && !next.starts_with('-')).then_some(())?;
    *slot = Some(next);
    Some(())
}

/// The call as `note confirm | dispute` reads it; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let (verb, rest) = rest.split_first()?;
    let verb = match verb.to_str()? {
        "confirm" => MarkVerb::Confirm,
        "dispute" => MarkVerb::Dispute,
        _ => return None,
    };
    let (mut fact, mut source, mut quote) = (None, None, None);
    let (mut note, mut approved, mut clear) = (None, false, false);
    let mut given = rest.iter();
    while let Some(word) = given.next() {
        let text = word.to_str()?;
        match text {
            "--fact" => value(&mut given, &mut fact)?,
            "--source" => value(&mut given, &mut source)?,
            "--quote" => value(&mut given, &mut quote)?,
            "--owner-approved" => (!std::mem::replace(&mut approved, true)).then_some(())?,
            "--clear" => {
                (verb == MarkVerb::Dispute && !std::mem::replace(&mut clear, true)).then_some(())?;
            }
            _ if text.starts_with('-') => return None,
            _ => (note.replace(text).is_none()).then_some(())?,
        }
    }
    let texts = match (fact, source, quote, clear) {
        (Some(f), Some(s), Some(q), false) => Some((f, s, q)),
        (None, None, None, true) => None,
        _ => return None,
    };
    Some(Words {
        verb,
        note: note?,
        texts,
        approved,
    })
}

/// Runs `mem note confirm | dispute` and returns its exit code; `None` when the call is not one this binary
/// answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["note"]).or_not_mine()?;
    let words = parse(rest).or_unparsed(&["note"], rest)?;
    let env = Env::from_process();
    let root = match cli::writable_store_folder(root_arg, &env, "note") {
        Ok(root) => root,
        Err(done) => return done,
    };
    let cwd = std::env::current_dir().ok();
    let today = config::today(&env);
    let request = MarkRequest {
        env: &env,
        store: Some(&root),
        cwd: cwd.as_deref(),
        note: words.note,
        verb: words.verb,
        texts: words.texts,
        approved: words.approved,
        today: &today,
        new_group: &cli::new_group,
    };
    cli::answer(mark_note(&request))
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    #[test]
    fn the_note_and_the_options_are_read_in_any_order() {
        for call in [
            &[
                "confirm", "n", "--fact", "a", "--source", "b", "--quote", "c",
            ][..],
            &[
                "confirm",
                "--quote",
                "c",
                "--fact",
                "a",
                "n",
                "--source",
                "b",
                "--owner-approved",
            ],
            &["dispute", "n", "--clear"],
            &["dispute", "--owner-approved", "--clear", "n"],
        ] {
            let call = argv(call);
            assert!(parse(&call).is_some(), "{call:?}");
        }
        let call = argv(&[
            "dispute", "n", "--fact", "", "--source", "b", "--quote", "c",
        ]);
        let words = parse(&call).expect("native");
        assert_eq!(words.texts, Some(("", "b", "c")));
        assert_eq!(words.note, "n");
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for call in [
            &[][..],
            &["edit", "n"],
            &["confirm", "n"],
            &["confirm", "n", "--clear"],
            &["confirm", "n", "--fact", "a", "--source", "b"],
            &[
                "confirm", "n", "--fact", "a", "--source", "b", "--quote", "-c",
            ],
            &[
                "confirm", "n", "--fact", "a", "--fact", "a", "--source", "b", "--quote", "c",
            ],
            &[
                "confirm", "n", "m", "--fact", "a", "--source", "b", "--quote", "c",
            ],
            &["confirm", "--fact", "a", "--source", "b", "--quote", "c"],
            &["confirm", "n", "--fact=a", "--source", "b", "--quote", "c"],
            &["confirm", "n", "--fa", "a", "--source", "b", "--quote", "c"],
            &[
                "dispute", "n", "--clear", "--fact", "a", "--source", "b", "--quote", "c",
            ],
            &["dispute", "n", "--clear", "--clear"],
            &["dispute", "n", "-h"],
        ] {
            let call = argv(call);
            assert!(parse(&call).is_none(), "{call:?}");
        }
    }
}
