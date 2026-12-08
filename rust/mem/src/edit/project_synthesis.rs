//! Mirrors `memory_cli/commands/synthesis.py` (`cmd_project_synthesis`, for `add`).
//!
//! `mem [--root ROOT] project-synthesis add NAME HEADING --paths A,B --body-file PATH` (`-` is standard input: read
//! whole after the decisions that need no body; a deferral after the read hands the bytes to `mem-py`, `stdin.rs`),
//! native with each option given once, spelled in full, its value in the next word and not starting with a dash. Any
//! other shape (`list`, `confirm`, a repeated, missing, unknown or abbreviated option, a `=` form, `--help`) and every
//! refusal of Python's go to `mem-py` unchanged (`mem_core::notes::add_project_part`): the decision is made before the
//! first write.

use crate::{cli, stdin};
use mem_core::config::{self, Env};
use mem_core::memories::Outcome;
use mem_core::notes::{ProjectPartRequest, add_project_part};
use std::ffi::OsString;

/// The words of `add`: the name, the heading and the two options.
struct Words<'a> {
    name: &'a str,
    heading: &'a str,
    paths: &'a str,
    body_file: &'a str,
}

/// `None` for any other shape: a repeated, unknown, abbreviated or `=` option, a value that starts with a dash (but
/// `--body-file -`) or is missing, another number of words.
fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let (verb, rest) = rest.split_first()?;
    (verb == "add").then_some(())?;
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

/// Runs `mem project-synthesis add` and returns its exit code; `None` when the call is not one this binary answers
/// by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["project-synthesis"])?;
    let words = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    config::resolve_store(root_arg, &env).ok()?;
    let cwd = std::env::current_dir().ok();
    let outcome = add_project_part(&ProjectPartRequest {
        env: &env,
        cwd: cwd.as_deref(),
        name: words.name,
        heading: words.heading,
        paths: words.paths,
        body_file: words.body_file,
        stdin: &|| stdin::python_text(stdin::read_all()?, &env),
        today: &config::today(&env),
    });
    match outcome {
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

    #[test]
    fn a_call_with_every_word_is_native_in_any_order() {
        for call in [
            ["add", "plans", "Head", "--paths", "a,b", "--body-file", "-"],
            ["add", "--body-file", "-", "plans", "--paths", "a,b", "Head"],
        ] {
            let call = words(&call);
            let Some(parsed) = parse(&call) else {
                panic!("native");
            };
            assert_eq!((parsed.name, parsed.heading), ("plans", "Head"));
            assert_eq!((parsed.paths, parsed.body_file), ("a,b", "-"));
        }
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
        let with = |more: &[&str]| words(&[&ADD[..], more].concat());
        for other in [
            words(&[]),
            words(&["list"]),
            words(&["confirm", "p:plans#x"]),
            words(&ADD[..6]),
            words(&["add", "plans", "Head", "--paths", "a"]),
            words(&["add", "plans", "--paths", "a", "--body-file", "b.md"]),
            with(&["extra"]),
            with(&["--paths", "b"]),
            with(&["--body-file", "-"]),
            with(&["--help"]),
            with(&["--path=a"]),
            with(&["--pa", "a"]),
            words(&["add", "plans", "-H", "--paths", "a", "--body-file", "b.md"]),
            words(&[
                "add",
                "plans",
                "Head",
                "--paths",
                "-a",
                "--body-file",
                "b.md",
            ]),
            words(&["add", "plans", "Head", "--paths", "a", "--body-file", "-x"]),
            words(&[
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
