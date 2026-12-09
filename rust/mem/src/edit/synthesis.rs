//! Mirrors `memory_cli/commands/synthesis.py` (`cmd_synthesis`, for `new`, `add`, `append` and `attach`).
//!
//! `mem [--root ROOT] synthesis new --title T --topics A,B --slug S [--summary-file PATH] [--owner-approved]`,
//! `mem synthesis add s:HANDLE --section HEADING --body-file PATH [--owner-approved]`,
//! `mem synthesis append s:HANDLE#SECTION --body-file PATH [--owner-approved]` and `mem synthesis attach NOTE
//! s:HANDLE#SECTION` (two words, no option; `mem_core::notes::attach_note`), native with each option given once,
//! spelled in full, its value in the next word and not starting with a dash (`--body-file -` and `--summary-file -` are the values that may,
//! standard input: read whole after the decisions that need no body; a deferral after the read hands the bytes to `mem-py`, `stdin.rs`). The
//! other options (the note options of `add`), a repeated, missing, unknown or abbreviated option, a
//! `=` form, `--help`, every other `synthesis` subcommand and every refusal of Python's go to `mem-py` unchanged
//! (`mem_core::notes::{new_synthesis, write_part}`): the decision is made before the first write.

use crate::{cli, stdin};
use mem_core::config::{self, Env};
use mem_core::memories::Outcome;
use mem_core::notes::{
    AttachRequest, NewSynthesisRequest, PartRequest, Verb, attach_note, new_synthesis, write_part,
};
use std::ffi::OsString;

const NEW_OPTIONS: [&str; 4] = ["title", "topics", "slug", "summary-file"];

/// What the words after `synthesis` ask for.
enum Call<'a> {
    New(NewWords<'a>),
    Part(PartWords<'a>),
    /// `attach NOTE s:HANDLE#SECTION`: the two words.
    Attach(&'a str, &'a str),
}

/// The options of `new` by name and whether the owner approved.
struct NewWords<'a> {
    title: &'a str,
    topics: &'a str,
    slug: &'a str,
    summary_file: Option<&'a str>,
    approved: bool,
}

/// The reference and the options of `add` and `append`.
struct PartWords<'a> {
    verb: Verb,
    target: &'a str,
    heading: Option<&'a str>,
    body_file: &'a str,
    approved: bool,
}

/// The options of a call that name a value (each at most once, spelled in full) and the words that are no option.
struct Options<'a> {
    given: Vec<(&'a str, &'a str)>,
    plain: Vec<&'a str>,
    approved: bool,
}

impl<'a> Options<'a> {
    /// `None` for a repeated, unknown, abbreviated or `=` option, a value that starts with a dash or is missing.
    fn read(words: &'a [OsString], valued: &[&str]) -> Option<Self> {
        let mut options = Options {
            given: Vec::new(),
            plain: Vec::new(),
            approved: false,
        };
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let word = word.to_str()?;
            let Some(name) = word.strip_prefix("--") else {
                (!word.starts_with('-')).then_some(())?;
                options.plain.push(word);
                continue;
            };
            if name == "owner-approved" {
                if std::mem::replace(&mut options.approved, true) {
                    return None;
                }
                continue;
            }
            let value = words.next()?.to_str().filter(|text| {
                !text.starts_with('-')
                    || (matches!(name, "body-file" | "summary-file") && *text == "-")
            })?;
            let fresh = valued.contains(&name) && options.find(name).is_none();
            fresh.then_some(())?;
            options.given.push((name, value));
        }
        Some(options)
    }

    fn find(&self, name: &str) -> Option<&'a str> {
        self.given
            .iter()
            .find(|(seen, _)| *seen == name)
            .map(|(_, v)| *v)
    }
}

fn parse(rest: &[OsString]) -> Option<Call<'_>> {
    let (verb, options) = rest.split_first()?;
    match verb.to_str()? {
        "new" => {
            let read = Options::read(options, &NEW_OPTIONS)?;
            read.plain.is_empty().then_some(())?;
            Some(Call::New(NewWords {
                title: read.find("title")?,
                topics: read.find("topics")?,
                slug: read.find("slug")?,
                summary_file: read.find("summary-file"),
                approved: read.approved,
            }))
        }
        "add" => part(
            Verb::Add,
            &Options::read(options, &["section", "body-file"])?,
        ),
        "append" => part(Verb::Append, &Options::read(options, &["body-file"])?),
        "attach" => {
            let words: Vec<&str> = options.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
            let &[note, target] = words.as_slice() else {
                return None;
            };
            let plain = |w: &str| !w.is_empty() && !w.starts_with('-');
            (plain(note) && plain(target)).then_some(Call::Attach(note, target))
        }
        _ => None,
    }
}

fn part<'a>(verb: Verb, read: &Options<'a>) -> Option<Call<'a>> {
    let &[target] = read.plain.as_slice() else {
        return None;
    };
    let heading = read.find("section");
    (heading.is_some() == (verb == Verb::Add)).then_some(())?;
    Some(Call::Part(PartWords {
        verb,
        target,
        heading,
        body_file: read.find("body-file")?,
        approved: read.approved,
    }))
}

/// Runs `mem synthesis new`, `add` or `append` and returns its exit code; `None` when the call is not one this
/// binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"])?;
    let call = parse(rest)?;
    let env = Env::from_process();
    if cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let root = config::resolve_store(root_arg, &env).ok()?;
    let today = config::today(&env);
    let cwd = std::env::current_dir().ok();
    let outcome = match call {
        Call::New(words) => new_synthesis(&NewSynthesisRequest {
            env: &env,
            store: root.as_deref(),
            cwd: cwd.as_deref(),
            title: words.title,
            topics: words.topics,
            slug: words.slug,
            summary_file: words.summary_file,
            stdin: &|| stdin::python_text(stdin::read_all()?, &env),
            approved: words.approved,
            today: &today,
        }),
        Call::Attach(note, target) => attach_note(&AttachRequest {
            env: &env,
            store: root.as_deref(),
            cwd: cwd.as_deref(),
            note,
            target,
        }),
        Call::Part(words) => write_part(&PartRequest {
            env: &env,
            store: root.as_deref(),
            cwd: cwd.as_deref(),
            verb: words.verb,
            target: words.target,
            heading: words.heading,
            body_file: words.body_file,
            stdin: &|| stdin::python_text(stdin::read_all()?, &env),
            approved: words.approved,
            today: &today,
        }),
    };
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
    use super::{Call, parse};
    use mem_core::notes::Verb;
    use std::ffi::OsString;

    fn words(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    const CALL: [&str; 8] = [
        "new",
        "--title",
        "T",
        "--topics",
        "a",
        "--slug",
        "s",
        "--owner-approved",
    ];
    const ADD: [&str; 6] = ["add", "s:a", "--section", "H", "--body-file", "b.md"];
    const APPEND: [&str; 4] = ["append", "s:a#h", "--body-file", "b.md"];

    #[test]
    fn a_call_with_every_option_once_is_native() {
        let call = words(&CALL);
        let Some(Call::New(parsed)) = parse(&call) else {
            panic!("native");
        };
        assert_eq!((parsed.title, parsed.topics, parsed.slug), ("T", "a", "s"));
        assert!(parsed.approved);
        let call = words(&CALL[..7]);
        assert!(matches!(parse(&call), Some(Call::New(w)) if !w.approved));
    }

    #[test]
    fn a_summary_file_is_a_path_or_standard_input() {
        for (given, kept) in [("x.md", "x.md"), ("-", "-")] {
            let call = words(&[&CALL[..7], &["--summary-file", given]].concat());
            let Some(Call::New(parsed)) = parse(&call) else {
                panic!("native");
            };
            assert_eq!(parsed.summary_file, Some(kept));
        }
        let call = words(&CALL[..7]);
        assert!(matches!(parse(&call), Some(Call::New(w)) if w.summary_file.is_none()));
    }

    #[test]
    fn a_part_is_native_with_its_words_in_any_order() {
        let add = words(&[
            "add",
            "--section",
            "H",
            "s:a",
            "--owner-approved",
            "--body-file",
            "b.md",
        ]);
        let Some(Call::Part(parsed)) = parse(&add) else {
            panic!("native");
        };
        assert_eq!(parsed.verb, Verb::Add);
        assert_eq!((parsed.target, parsed.heading), ("s:a", Some("H")));
        assert_eq!(parsed.body_file, "b.md");
        assert!(parsed.approved);
        let append = words(&APPEND);
        let Some(Call::Part(parsed)) = parse(&append) else {
            panic!("native");
        };
        assert_eq!(parsed.verb, Verb::Append);
        assert_eq!((parsed.target, parsed.heading), ("s:a#h", None));
    }

    #[test]
    fn standard_input_is_the_one_value_that_starts_with_a_dash() {
        let add = words(&["add", "--body-file", "-", "s:a", "--section", "H"]);
        let Some(Call::Part(parsed)) = parse(&add) else {
            panic!("native");
        };
        assert_eq!((parsed.body_file, parsed.target), ("-", "s:a"));
        let append = words(&["append", "s:a#h", "--body-file", "-"]);
        assert!(matches!(parse(&append), Some(Call::Part(w)) if w.body_file == "-"));
    }

    #[test]
    fn an_attach_is_native_with_its_two_words_and_no_option() {
        let call = words(&["attach", "lru", "s:a#h"]);
        assert!(matches!(parse(&call), Some(Call::Attach("lru", "s:a#h"))));
        for other in [
            words(&["attach"]),
            words(&["attach", "lru"]),
            words(&["attach", "lru", "s:a#h", "x"]),
            words(&["attach", "lru", "--owner-approved", "s:a#h"]),
            words(&["attach", "-lru", "s:a#h"]),
            words(&["attach", "lru", "--help"]),
            words(&["attach", "", "s:a#h"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        let with = |more: &[&str]| words(&[&CALL[..7], more].concat());
        let add_with = |more: &[&str]| words(&[&ADD[..], more].concat());
        let append_with = |more: &[&str]| words(&[&APPEND[..], more].concat());
        for other in [
            words(&[]),
            words(&["add", "--title", "T"]),
            words(&CALL[..5]),
            with(&["--summary-file", "x", "--summary-file", "y"]),
            with(&["--summary-file", "-x"]),
            add_with(&["--summary-file", "x"]),
            with(&["--slug", "again"]),
            with(&["--owner-approved", "--owner-approved"]),
            with(&["--title=x"]),
            with(&["--sl", "x"]),
            with(&["--help"]),
            with(&["extra"]),
            words(&["add", "s:a", "--section", "-H", "--body-file", "b.md"]),
            words(&["add", "s:a", "--section", "H", "--body-file", "-x"]),
            words(&["add", "s:a", "--section", "-", "--body-file", "b.md"]),
            words(&["append", "s:a#h", "-", "--body-file", "b.md"]),
            words(&["new", "--title", "-t", "--topics", "a", "--slug", "s"]),
            words(&["new", "--title", "T", "--topics", "a", "--slug"]),
            words(&ADD[..5]),
            words(&["add", "s:a", "--body-file", "b.md"]),
            words(&["add", "--section", "H", "--body-file", "b.md"]),
            add_with(&["--note-slug", "n"]),
            add_with(&["--origin", "research"]),
            add_with(&["--section", "again"]),
            add_with(&["s:b"]),
            add_with(&["--sec", "x"]),
            words(&["append", "s:a#h"]),
            append_with(&["--section", "H"]),
            append_with(&["--help"]),
            append_with(&["--body-file", "c.md"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
