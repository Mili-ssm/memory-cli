//! Mirrors `memory_cli/commands/edit.py` (`cmd_unify`).
//!
//! `mem [--root ROOT] unify KEEP OTHER... --body-file PATH [--owner-approved] [--drop]`: one block of two words or
//! more that do not start with a dash, `--body-file` once with its value in the next word (a path, or `-` for
//! standard input: read whole after the decisions that need no body; a deferral after the read hands the bytes to
//! `mem-py`, `stdin.rs`), and the two flags at most once, spelled in full, anywhere around the words. `--help` and
//! `-h`, a missing word or `--body-file`, an abbreviation, a `=` form, a word split by an option and every refusal
//! of Python's that this port does not word go to `mem-py` unchanged (`mem_core::notes::unify_notes`): the
//! decision is made before the first write. The text of an argparse usage error is Python's on every system.

use crate::cli::{Handled, OrDefer};
use crate::{cli, stdin};
use mem_core::config::{self, Env};
use mem_core::notes::{UnifyRequest, unify_notes};
use std::ffi::OsString;

/// The words and options of a call.
#[derive(Debug, PartialEq, Eq)]
struct Words<'a> {
    keep: &'a str,
    others: Vec<&'a str>,
    body_file: &'a str,
    drop: bool,
    approved: bool,
}

/// The call as `unify` reads it; `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let mut positionals: Vec<&str> = Vec::new();
    let (mut body_file, mut drop, mut approved) = (None, false, false);
    let mut block_closed = false;
    let mut given = rest.iter();
    while let Some(word) = given.next() {
        let text = word.to_str()?;
        match text {
            "--body-file" => {
                let value = given.next()?.to_str()?;
                (body_file.is_none() && (value == "-" || !value.starts_with('-'))).then_some(())?;
                body_file = Some(value);
            }
            "--drop" => (!std::mem::replace(&mut drop, true)).then_some(())?,
            "--owner-approved" => (!std::mem::replace(&mut approved, true)).then_some(())?,
            _ if text.starts_with('-') => return None,
            _ => {
                // argparse takes the words in one block: an option between two of them is Python's
                (!block_closed).then_some(())?;
                positionals.push(text);
                continue;
            }
        }
        block_closed = !positionals.is_empty();
    }
    let (keep, others) = positionals.split_first()?;
    (!others.is_empty()).then_some(Words {
        keep,
        others: others.to_vec(),
        body_file: body_file?,
        drop,
        approved,
    })
}

/// Runs `mem unify` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["unify"]).or_not_mine()?;
    let words = parse(rest).or_unparsed(&["unify"], rest)?;
    let env = Env::from_process();
    if let Err(done) = cli::sandbox_gate(&env, "unify", &[("body_file", words.body_file)]) {
        return done;
    }
    let root = match cli::writable_store_folder(root_arg, &env, "unify") {
        Ok(root) => root,
        Err(done) => return done,
    };
    let cwd = std::env::current_dir().ok();
    let today = config::today(&env);
    let request = UnifyRequest {
        env: &env,
        store: Some(&root),
        cwd: cwd.as_deref(),
        keep: words.keep,
        others: &words.others,
        body_file: words.body_file,
        stdin: &|| stdin::python_text(stdin::read_all()?, &env),
        drop: words.drop,
        approved: words.approved,
        today: &today,
        new_group: &cli::new_group,
    };
    cli::answer(unify_notes(&request))
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    #[test]
    fn the_words_and_the_options_are_read_in_any_order_around_one_block() {
        for call in [
            &["a", "b", "--body-file", "x"][..],
            &["--body-file", "x", "a", "b"],
            &[
                "--drop",
                "a",
                "b",
                "c",
                "--body-file",
                "-",
                "--owner-approved",
            ],
        ] {
            let call = argv(call);
            assert!(parse(&call).is_some(), "{call:?}");
        }
        let call = argv(&["a", "b", "c", "--body-file", "x", "--drop"]);
        let words = parse(&call).expect("native");
        assert_eq!(
            (words.keep, words.others.as_slice()),
            ("a", &["b", "c"][..])
        );
        assert_eq!(
            (words.body_file, words.drop, words.approved),
            ("x", true, false)
        );
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        for call in [
            &[][..],
            &["a", "--body-file", "x"],
            &["a", "b"],
            &["a", "b", "--body-file"],
            &["a", "b", "--body-file", "-x"],
            &["a", "b", "--body-file", "x", "--body-file", "y"],
            &["a", "--body-file", "x", "b"],
            &["a", "b", "--drop", "--drop", "--body-file", "x"],
            &["a", "b", "--body-file=x"],
            &["a", "b", "--body", "x"],
            &["a", "b", "-h"],
            &["a", "b", "--", "--body-file", "x"],
            &["a", "b", "-", "--body-file", "x"],
        ] {
            let call = argv(call);
            assert!(parse(&call).is_none(), "{call:?}");
        }
    }
}
