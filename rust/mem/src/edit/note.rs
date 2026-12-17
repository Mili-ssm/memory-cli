//! Mirrors `memory_cli/commands/edit.py` (`cmd_note_mark`, `cmd_note`).
//!
//! `mem [--root ROOT] note edit NOTE [--section HEADING --body-file PATH] [--claim TEXT] [--topics A,B] [--shrink]
//! [--owner-approved]`, read as the two below read theirs (a body file `-` reads standard input; a call with neither
//! `--section` nor `--claim` nor `--topics`, or with only one of `--section` and `--body-file`: Python words those
//! with argparse).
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
use crate::stdin;
use mem_core::config::{self, Env};
use mem_core::notes::{EditRequest, MarkRequest, MarkVerb, edit_note, mark_note};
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

/// The call: a verdict on a note, or an edit of it.
enum Call<'a> {
    Mark(Words<'a>),
    Edit(EditWords<'a>),
}

/// The words and options of a `note edit` call.
#[derive(Debug, PartialEq, Eq)]
struct EditWords<'a> {
    note: &'a str,
    section: Option<(&'a str, &'a str)>,
    claim: Option<&'a str>,
    topics: Option<&'a str>,
    shrink: bool,
    approved: bool,
}

/// The value of an option: the next word, a text that does not start with a dash, for an option not given yet.
fn value<'a>(given: &mut std::slice::Iter<'a, OsString>, slot: &mut Option<&'a str>) -> Option<()> {
    let next = given.next()?.to_str()?;
    (slot.is_none() && !next.starts_with('-')).then_some(())?;
    *slot = Some(next);
    Some(())
}

/// The call as `note edit` reads it; `None` for any other shape.
fn parse_edit(rest: &[OsString]) -> Option<EditWords<'_>> {
    let (mut section, mut body_file, mut claim, mut topics) = (None, None, None, None);
    let (mut note, mut approved, mut shrink) = (None, false, false);
    let mut given = rest.iter();
    while let Some(word) = given.next() {
        let text = word.to_str()?;
        match text {
            "--section" => value(&mut given, &mut section)?,
            "--body-file" => {
                // `-` alone is no option: it names standard input
                let named = given.as_slice().first().and_then(|word| word.to_str());
                if named == Some("-") && body_file.is_none() {
                    given.next();
                    body_file = Some("-");
                } else {
                    value(&mut given, &mut body_file)?;
                }
            }
            "--claim" => value(&mut given, &mut claim)?,
            "--topics" => value(&mut given, &mut topics)?,
            "--shrink" => (!std::mem::replace(&mut shrink, true)).then_some(())?,
            "--owner-approved" => (!std::mem::replace(&mut approved, true)).then_some(())?,
            _ if text.starts_with('-') => return None,
            _ => (note.replace(text).is_none()).then_some(())?,
        }
    }
    if section.is_none() && claim.is_none() && topics.is_none() {
        return None;
    }
    // an empty body file is no body
    let section = match (section, body_file) {
        (Some(heading), Some(file)) if !file.is_empty() => Some((heading, file)),
        (None, None) => None,
        _ => return None,
    };
    Some(EditWords {
        note: note?,
        section,
        claim,
        topics,
        shrink,
        approved,
    })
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
    let call = if rest.first().and_then(|word| word.to_str()) == Some("edit") {
        Call::Edit(parse_edit(&rest[1..]).or_unparsed(&["note"], rest)?)
    } else {
        Call::Mark(parse(rest).or_unparsed(&["note"], rest)?)
    };
    let env = Env::from_process();
    // the sandbox's file rule comes first, as in Python's `_dispatch`: a body file outside the session's folders
    let body_file = match &call {
        Call::Edit(EditWords {
            section: Some((_, file)),
            ..
        }) => vec![("body_file", *file)],
        _ => Vec::new(),
    };
    if let Err(done) = cli::sandbox_gate(&env, "note", &body_file) {
        return done;
    }
    let root = match cli::writable_store_folder(root_arg, &env, "note") {
        Ok(root) => root,
        Err(done) => return done,
    };
    let cwd = std::env::current_dir().ok();
    let today = config::today(&env);
    let words = match call {
        Call::Mark(words) => words,
        Call::Edit(edit) => {
            return cli::answer(edit_note(&EditRequest {
                env: &env,
                store: Some(&root),
                cwd: cwd.as_deref(),
                note: edit.note,
                section: edit.section,
                claim: edit.claim,
                topics: edit.topics,
                shrink: edit.shrink,
                approved: edit.approved,
                today: &today,
                new_group: &cli::new_group,
                stdin: &|| stdin::python_text(stdin::read_all()?, &env),
            }));
        }
    };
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
    use super::{parse, parse_edit};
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

    #[test]
    fn note_edit_reads_its_options_in_any_order_and_leaves_the_rest_to_python() {
        for call in [
            &["n", "--claim", "c"][..],
            &["--topics", "a,b", "n", "--shrink", "--owner-approved"],
            &["n", "--section", "H", "--body-file", "f"],
            &["n", "--section", "H", "--body-file", "-"],
        ] {
            let call = argv(call);
            assert!(parse_edit(&call).is_some(), "{call:?}");
        }
        for call in [
            &[][..],
            &["n"],
            &["n", "--section", "H"],
            &["n", "--body-file", "f", "--claim", "c"],
            &["n", "--section", "H", "--body-file", ""],
            &[
                "n",
                "--section",
                "H",
                "--body-file",
                "-",
                "--body-file",
                "-",
            ],
            &["n", "--claim", "-c"],
            &["n", "--claim", "a", "--claim", "b"],
            &["n", "m", "--claim", "a"],
            &["n", "--claim=a"],
            &["n", "--shrink", "--shrink", "--claim", "a"],
        ] {
            let call = argv(call);
            assert!(parse_edit(&call).is_none(), "{call:?}");
        }
    }
}
