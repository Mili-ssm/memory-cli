//! Mirrors `memory_cli/commands/synthesis.py` (`cmd_project_synthesis`: `add`, `list`, `confirm`).
//!
//! `mem [--root ROOT] project-synthesis add NAME HEADING --paths A,B --body-file PATH` (`-` is standard input: read
//! whole after the decisions that need no body; a deferral after the read hands the bytes to `mem-py`, `stdin.rs`),
//! native with each option given once, spelled in full, its value in the next word and not starting with a dash.
//! `mem project-synthesis list` and `confirm PART` (a word that does not start with a dash) are native too
//! (`list_project_parts`, `confirm_project_part`). Any other shape (a repeated, missing, unknown or abbreviated
//! option, a `=` form, `--help`) and every case this port does not judge exactly go to `mem-py` unchanged: the
//! decision is made before the first write.

use crate::cli::{Handled, OrDefer};
use crate::{cli, stdin};
use mem_core::config::{self, Env};
use mem_core::notes::{
    ProjectPartRequest, add_project_part, confirm_project_part, list_project_parts,
};
use std::ffi::OsString;

/// The words of `add`: the name, the heading and the two options.
struct Words<'a> {
    name: &'a str,
    heading: &'a str,
    paths: &'a str,
    body_file: &'a str,
}

/// The words after `add`; `None` for any other shape: a repeated, unknown, abbreviated or `=` option, a value that starts with a dash (but
/// `--body-file -`) or is missing, another number of words.
fn parse_add(rest: &[OsString]) -> Option<Words<'_>> {
    let (mut plain, mut paths, mut body_file) = (Vec::new(), None, None);
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let word = word.to_str()?;
        let slot = match word {
            "--paths" => &mut paths,
            "--body-file" => &mut body_file,
            _ if word.starts_with('-') => return None,
            _ => {
                plain.push(word);
                continue;
            }
        };
        let value = words
            .next()?
            .to_str()
            .filter(|text| !text.starts_with('-') || (word == "--body-file" && *text == "-"))?;
        slot.replace(value).is_none().then_some(())?;
    }
    let [name, heading] = plain.as_slice() else {
        return None;
    };
    Some(Words {
        name,
        heading,
        paths: paths?,
        body_file: body_file?,
    })
}

/// The call: `add` and its words, `list`, or `confirm` and its part.
enum Call<'a> {
    Add(Words<'a>),
    List,
    Confirm(&'a str),
}

/// `None` for any other shape (see `parse_add`; `list` takes no word, `confirm` one that does not start with a dash).
fn parse(rest: &[OsString]) -> Option<Call<'_>> {
    let (verb, rest) = rest.split_first()?;
    match (verb.to_str()?, rest) {
        ("add", rest) => parse_add(rest).map(Call::Add),
        ("list", []) => Some(Call::List),
        ("confirm", [part]) => part
            .to_str()
            .filter(|part| !part.starts_with('-'))
            .map(Call::Confirm),
        _ => None,
    }
}

/// Runs `mem project-synthesis add`, `list` or `confirm` and returns its exit code; `None` when the call is not one
/// this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["project-synthesis"]).or_not_mine()?;
    let call = parse(rest).or_unparsed(&["project-synthesis"], rest)?;
    let env = Env::from_process();
    // Python's refusal (`--body-file` outside the readable folders) comes once its parser accepted the line
    if let Call::Add(words) = &call
        && let Err(done) =
            cli::sandbox_gate(&env, "project-synthesis", &[("body_file", words.body_file)])
    {
        return done;
    }
    cli::resolve_store(root_arg, &env)?;
    let cwd = std::env::current_dir().ok();
    let outcome = match call {
        Call::Add(words) => add_project_part(&ProjectPartRequest {
            env: &env,
            cwd: cwd.as_deref(),
            name: words.name,
            heading: words.heading,
            paths: words.paths,
            body_file: words.body_file,
            stdin: &|| stdin::python_text(stdin::read_all()?, &env),
            today: &config::today(&env),
        }),
        Call::List => list_project_parts(&env, cwd.as_deref(), &config::today(&env)),
        Call::Confirm(part) => {
            confirm_project_part(&env, cwd.as_deref(), part, &config::today(&env))
        }
    };
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Call, parse};
    use crate::cli::argv;

    #[test]
    fn a_call_with_every_word_is_native_in_any_order() {
        for call in [
            ["add", "plans", "Head", "--paths", "a,b", "--body-file", "-"],
            ["add", "--body-file", "-", "plans", "--paths", "a,b", "Head"],
        ] {
            let call = argv(&call);
            let Some(Call::Add(parsed)) = parse(&call) else {
                panic!("native");
            };
            assert_eq!((parsed.name, parsed.heading), ("plans", "Head"));
            assert_eq!((parsed.paths, parsed.body_file), ("a,b", "-"));
        }
    }

    #[test]
    fn list_and_confirm_are_native() {
        assert!(matches!(parse(&argv(&["list"])), Some(Call::List)));
        assert!(matches!(
            parse(&argv(&["confirm", "p:plans#x"])),
            Some(Call::Confirm("p:plans#x"))
        ));
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        const ADD: [&str; 7] = [
            "add",
            "plans",
            "Head",
            "--paths",
            "a",
            "--body-file",
            "b.md",
        ];
        let with = |more: &[&str]| argv(&[&ADD[..], more].concat());
        for other in [
            argv(&[]),
            argv(&["list", "extra"]),
            argv(&["confirm"]),
            argv(&["confirm", "p:plans#x", "more"]),
            argv(&["confirm", "-x"]),
            argv(&ADD[..6]),
            argv(&["add", "plans", "Head", "--paths", "a"]),
            argv(&["add", "plans", "--paths", "a", "--body-file", "b.md"]),
            with(&["extra"]),
            with(&["--paths", "b"]),
            with(&["--body-file", "-"]),
            with(&["--help"]),
            with(&["--path=a"]),
            with(&["--pa", "a"]),
            argv(&["add", "plans", "-H", "--paths", "a", "--body-file", "b.md"]),
            argv(&[
                "add",
                "plans",
                "Head",
                "--paths",
                "-a",
                "--body-file",
                "b.md",
            ]),
            argv(&["add", "plans", "Head", "--paths", "a", "--body-file", "-x"]),
            argv(&[
                "add",
                "plans",
                "Head",
                "--paths",
                "-",
                "--body-file",
                "b.md",
            ]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
