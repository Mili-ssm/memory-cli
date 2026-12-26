//! Mirrors `memory_cli/commands/integrate.py` (`_integrate`, `_run`).
//!
//! `mem [--root ROOT] synthesis integrate [FILE] [--candidates] [--recover] [--group G] [--expect-notes J]` is
//! native for every line argparse accepts, but a valued option whose value starts with a dash, which hands over
//! (`cli::canonical` has spelled abbreviations and `=` forms in full; each option is read here in its full spelling,
//! its value the next word, the last
//! occurrence of a valued option winning as argparse's `store`). Python's own rule then decides, before any side
//! effect: exactly one of a non-empty file, `--candidates` and `--recover`, and a non-empty `--group` or
//! `--expect-notes` only with a file, else `give a rows file or --candidates, not both` (exit 2). The three forms:
//! listing (`mem_core::notes::integrate_candidates`, read only), `--recover` (`mem_core::notes::recover_journal`)
//! and a file of `append` and `unit N` rows (`mem_core::notes::integrate_rows`). A line argparse refuses (a second
//! file, an unknown option, `--help`) goes to `mem-py` byte-exact (`cli::unparsed` tells which), as does an empty
//! file word (whether the sandbox allows `""` is Python's) and every store this port reads differently.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::notes::{
    INTEGRATE_FOLDER, IntegrateRowsRequest, integrate_candidates, integrate_rows, recover_journal,
};
use std::ffi::OsString;

/// What argparse reads from the words after `integrate`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Words<'a> {
    file: Option<&'a str>,
    candidates: bool,
    recover: bool,
    group: Option<&'a str>,
    expect_notes: Option<&'a str>,
}

/// `None` unless every word is the file (at most one), a flag or a valued option in its full spelling.
fn parse(words: &[OsString]) -> Option<Words<'_>> {
    let mut found = Words::default();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        let slot = match word {
            "--candidates" => {
                found.candidates = true;
                continue;
            }
            "--recover" => {
                found.recover = true;
                continue;
            }
            "--group" => &mut found.group,
            "--expect-notes" => &mut found.expect_notes,
            _ if word.starts_with('-') => return None,
            _ => {
                found.file.is_none().then_some(())?;
                found.file = Some(word);
                continue;
            }
        };
        *slot = Some(words.next()?.to_str().filter(|v| !v.starts_with('-'))?);
    }
    Some(found)
}

/// Which form Python's `_integrate` runs, or `None` for its refusal (`give a rows file or --candidates, not both`).
#[derive(Debug, PartialEq, Eq)]
enum Form<'a> {
    Candidates,
    Recover,
    Rows(&'a str),
}

impl<'a> Words<'a> {
    /// `sum(bool(x) for x in (file, candidates, recover)) != 1`, or a truthy group or expected notes without a file.
    fn form(&self) -> Option<Form<'a>> {
        let file = self.file.filter(|file| !file.is_empty());
        let given = |value: Option<&str>| value.is_some_and(|v| !v.is_empty());
        let chosen =
            usize::from(file.is_some()) + usize::from(self.candidates) + usize::from(self.recover);
        if chosen != 1 || ((given(self.group) || given(self.expect_notes)) && file.is_none()) {
            return None;
        }
        match file {
            Some(file) => Some(Form::Rows(file)),
            None if self.candidates => Some(Form::Candidates),
            None => Some(Form::Recover),
        }
    }
}

/// Runs `mem synthesis integrate` and returns the exit code; `None` when the call is not one this binary answers
/// by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"]).or_not_mine()?;
    let Some((verb, options)) = rest.split_first() else {
        return cli::not_mine();
    };
    if verb != "integrate" {
        return cli::not_mine();
    }
    let words = parse(options).or_unparsed(&["synthesis"], rest)?;
    if words.file == Some("") {
        return cli::unported("an empty rows file name");
    }
    let env = Env::from_process();
    let file = words.file.map(|file| ("file", file));
    if let Err(done) = cli::sandbox_gate(&env, "synthesis", file.as_slice()) {
        return done;
    }
    let root = match cli::store_folder_refusing(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    if matches!(words.form(), Some(Form::Rows(_) | Form::Recover))
        && let Err(done) = cli::listed_note_folders(&root)
    {
        return done;
    }
    let outcome = match words.form() {
        None => return Ok(cli::refuse("give a rows file or --candidates, not both")),
        Some(Form::Recover) => recover_journal(Some(&root), INTEGRATE_FOLDER),
        Some(Form::Candidates) => integrate_candidates(&root),
        Some(Form::Rows(file)) => integrate_rows(&IntegrateRowsRequest {
            env: &env,
            store: Some(&root),
            cwd: std::env::current_dir().ok().as_deref(),
            file,
            group: words.group,
            expect_notes: words.expect_notes,
            today: &config::today(&env),
            new_group: &cli::new_group,
        }),
    };
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Words, parse};
    use crate::cli::argv;

    /// The form named, `refused` for Python's mixed-choice refusal and `unread` for a line this parser leaves.
    fn form(words: &[&str]) -> String {
        let given = argv(words);
        parse(&given).map_or("unread".to_owned(), |found| {
            found
                .form()
                .map_or("refused".to_owned(), |form| format!("{form:?}"))
        })
    }

    #[test]
    fn every_line_argparse_accepts_is_read() {
        let given = argv(&["r.txt", "--group", "g", "--expect-notes", "j"]);
        assert_eq!(
            parse(&given),
            Some(Words {
                file: Some("r.txt"),
                group: Some("g"),
                expect_notes: Some("j"),
                ..Words::default()
            })
        );
        let last = argv(&[
            "--group",
            "a",
            "--group",
            "b",
            "--candidates",
            "--candidates",
        ]);
        let found = parse(&last).expect("parsed");
        assert_eq!((found.group, found.candidates), (Some("b"), true));
        assert!(parse(&argv(&["--group", "g", "r.txt"])).is_some());
        assert!(parse(&argv(&["--candidates", "r.txt"])).is_some());
    }

    #[test]
    fn a_line_argparse_refuses_or_this_parser_does_not_read_is_none() {
        for other in [
            argv(&["a", "b"]),
            argv(&["r", "--group"]),
            argv(&["r", "--group", "--expect-notes"]),
            argv(&["r", "--group=a"]),
            argv(&["r", "--grou", "a"]),
            argv(&["--help"]),
            argv(&["-"]),
            argv(&["--recover", "--group", "-g"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }

    #[test]
    fn the_form_follows_pythons_count_and_its_group_rule() {
        assert_eq!(form(&["--candidates"]), "Candidates");
        assert_eq!(form(&["--recover"]), "Recover");
        assert_eq!(form(&["r.txt"]), "Rows(\"r.txt\")");
        // an empty group is falsy: it does not make the call mixed
        assert_eq!(form(&["--recover", "--group", ""]), "Recover");
        for refused in [
            &[][..],
            &["--candidates", "--recover"],
            &["--candidates", "r.txt"],
            &["--recover", "r.txt"],
            &["--candidates", "--group", "g"],
            &["--group", "g"],
            &["--expect-notes", "j", "--recover"],
        ] {
            assert_eq!(form(refused), "refused", "{refused:?}");
        }
    }
}
