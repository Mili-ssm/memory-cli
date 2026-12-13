//! Mirrors `memory_cli/commands/synthesis.py` (`cmd_synthesis`, for `new`, `add`, `append`, `attach`, `list` and
//! `topics`; `refs` is parsed here and handed over as unported).
//!
//! `mem [--root ROOT] synthesis new --title T --topics A,B --slug S [--summary-file PATH] [--owner-approved]`,
//! `mem synthesis list [--topic ID]` and `mem synthesis topics s:HANDLE ID,ID` (two words, no option), and
//! `mem synthesis add s:HANDLE --section HEADING --body-file PATH [--owner-approved]`,
//! `mem synthesis append s:HANDLE#SECTION --body-file PATH [--owner-approved]` and `mem synthesis attach NOTE
//! s:HANDLE#SECTION` (two words, empty or not, no option; `mem_core::notes::attach_note`), native with each option given once,
//! spelled in full, its value in the next word and not starting with a dash (`--body-file -` and `--summary-file -` are the values that may,
//! standard input: read whole after the decisions that need no body; a deferral after the read hands the bytes to `mem-py`, `stdin.rs`). The
//! other options (the note options of `add`), a repeated, missing, unknown or abbreviated option, a
//! `=` form, `--help` and every other `synthesis` subcommand (`rename`, `remove`, `detach`, `edit`, `refs`) go to `mem-py` unchanged, and so does what
//! `mem_core::notes::{new_synthesis, write_part}` cannot judge as Python does (`write_part` answers its refusals itself): the
//! decision is made before the first write.

use crate::cli::{Handled, OrDefer};
use crate::{cli, stdin};
use mem_core::config::{self, Env};
use mem_core::notes::{
    AttachRequest, NewSynthesisRequest, PartRequest, TopicsRequest, Verb, attach_note,
    list_syntheses, new_synthesis, replace_topics, write_part,
};
use std::ffi::OsString;

const NEW_OPTIONS: [&str; 4] = ["title", "topics", "slug", "summary-file"];

/// What the words after `synthesis` ask for.
enum Call<'a> {
    New(NewWords<'a>),
    Part(PartWords<'a>),
    /// `attach NOTE s:HANDLE#SECTION`: the two words.
    Attach(&'a str, &'a str),
    /// `list [--topic ID]`.
    List(Option<&'a str>),
    /// `topics s:HANDLE TOPICS`: the two words.
    Topics(&'a str, &'a str),
    /// `refs s:HANDLE --file PATH`: parsed, then left to Python.
    Refs,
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
            let plain = |w: &str| !w.starts_with('-');
            (plain(note) && plain(target)).then_some(Call::Attach(note, target))
        }
        "list" => {
            let read = Options::read(options, &["topic"])?;
            (read.plain.is_empty() && !read.approved).then_some(())?;
            Some(Call::List(read.find("topic")))
        }
        "topics" => {
            let words: Vec<&str> = options.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
            let &[target, topics] = words.as_slice() else {
                return None;
            };
            let plain = |w: &str| !w.starts_with('-');
            (plain(target) && plain(topics)).then_some(Call::Topics(target, topics))
        }
        "refs" => {
            let read = Options::read(options, &["file"])?;
            (read.plain.len() == 1 && !read.approved && read.find("file").is_some())
                .then_some(Call::Refs)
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
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"]).or_not_mine()?;
    // Another module (integrate, split...) owns the other verbs: their hand-over reason must win. Keep in step
    // with the verbs `parse` matches.
    if !matches!(
        rest.first().and_then(|verb| verb.to_str()),
        Some("new" | "add" | "append" | "attach" | "list" | "topics" | "refs")
    ) {
        return cli::not_mine();
    }
    let call = parse(rest).or_unparsed(&["synthesis"], rest)?;
    if matches!(call, Call::Refs) {
        // the references of a part are rewritten by the engine of `syntheses/units.py`, not ported yet
        return cli::unported("synthesis refs: the unit and reference engine is not ported");
    }
    let env = Env::from_process();
    let files: Vec<(&str, &str)> = match &call {
        Call::New(words) => words
            .summary_file
            .map(|file| ("summary_file", file))
            .into_iter()
            .collect(),
        Call::Part(words) => vec![("body_file", words.body_file)],
        Call::Attach(..) | Call::List(_) | Call::Topics(..) | Call::Refs => Vec::new(),
    };
    if let Err(done) = cli::sandbox_gate(&env, "synthesis", &files) {
        return done;
    }
    if let Call::List(topic) = call {
        return match cli::store_folder(root_arg, &env) {
            Ok(root) => cli::answer(list_syntheses(&root, topic)),
            Err(done) => done,
        };
    }
    let root = cli::resolve_store(root_arg, &env)?;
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
        Call::Topics(target, topics) => replace_topics(&TopicsRequest {
            env: &env,
            store: root.as_deref(),
            cwd: cwd.as_deref(),
            target,
            topics,
            today: &today,
        }),
        Call::List(_) | Call::Refs => return cli::not_mine(),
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
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Call, parse};
    use crate::cli::argv;
    use mem_core::notes::Verb;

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
        let call = argv(&CALL);
        let Some(Call::New(parsed)) = parse(&call) else {
            panic!("native");
        };
        assert_eq!((parsed.title, parsed.topics, parsed.slug), ("T", "a", "s"));
        assert!(parsed.approved);
        let call = argv(&CALL[..7]);
        assert!(matches!(parse(&call), Some(Call::New(w)) if !w.approved));
    }

    #[test]
    fn a_summary_file_is_a_path_or_standard_input() {
        for (given, kept) in [("x.md", "x.md"), ("-", "-")] {
            let call = argv(&[&CALL[..7], &["--summary-file", given]].concat());
            let Some(Call::New(parsed)) = parse(&call) else {
                panic!("native");
            };
            assert_eq!(parsed.summary_file, Some(kept));
        }
        let call = argv(&CALL[..7]);
        assert!(matches!(parse(&call), Some(Call::New(w)) if w.summary_file.is_none()));
    }

    #[test]
    fn a_part_is_native_with_its_words_in_any_order() {
        let add = argv(&[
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
        let append = argv(&APPEND);
        let Some(Call::Part(parsed)) = parse(&append) else {
            panic!("native");
        };
        assert_eq!(parsed.verb, Verb::Append);
        assert_eq!((parsed.target, parsed.heading), ("s:a#h", None));
    }

    #[test]
    fn standard_input_is_the_one_value_that_starts_with_a_dash() {
        let add = argv(&["add", "--body-file", "-", "s:a", "--section", "H"]);
        let Some(Call::Part(parsed)) = parse(&add) else {
            panic!("native");
        };
        assert_eq!((parsed.body_file, parsed.target), ("-", "s:a"));
        let append = argv(&["append", "s:a#h", "--body-file", "-"]);
        assert!(matches!(parse(&append), Some(Call::Part(w)) if w.body_file == "-"));
    }

    #[test]
    fn an_attach_is_native_with_its_two_words_and_no_option() {
        let call = argv(&["attach", "lru", "s:a#h"]);
        assert!(matches!(parse(&call), Some(Call::Attach("lru", "s:a#h"))));
        // an empty word is a name Python refuses in its own words
        let empty = argv(&["attach", "", ""]);
        assert!(matches!(parse(&empty), Some(Call::Attach("", ""))));
        for other in [
            argv(&["attach"]),
            argv(&["attach", "lru"]),
            argv(&["attach", "lru", "s:a#h", "x"]),
            argv(&["attach", "lru", "--owner-approved", "s:a#h"]),
            argv(&["attach", "-lru", "s:a#h"]),
            argv(&["attach", "lru", "--help"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        let with = |more: &[&str]| argv(&[&CALL[..7], more].concat());
        let add_with = |more: &[&str]| argv(&[&ADD[..], more].concat());
        let append_with = |more: &[&str]| argv(&[&APPEND[..], more].concat());
        for other in [
            argv(&[]),
            argv(&["add", "--title", "T"]),
            argv(&CALL[..5]),
            with(&["--summary-file", "x", "--summary-file", "y"]),
            with(&["--summary-file", "-x"]),
            add_with(&["--summary-file", "x"]),
            with(&["--slug", "again"]),
            with(&["--owner-approved", "--owner-approved"]),
            with(&["--title=x"]),
            with(&["--sl", "x"]),
            with(&["--help"]),
            with(&["extra"]),
            argv(&["add", "s:a", "--section", "-H", "--body-file", "b.md"]),
            argv(&["add", "s:a", "--section", "H", "--body-file", "-x"]),
            argv(&["add", "s:a", "--section", "-", "--body-file", "b.md"]),
            argv(&["append", "s:a#h", "-", "--body-file", "b.md"]),
            argv(&["new", "--title", "-t", "--topics", "a", "--slug", "s"]),
            argv(&["new", "--title", "T", "--topics", "a", "--slug"]),
            argv(&ADD[..5]),
            argv(&["add", "s:a", "--body-file", "b.md"]),
            argv(&["add", "--section", "H", "--body-file", "b.md"]),
            add_with(&["--note-slug", "n"]),
            add_with(&["--origin", "research"]),
            add_with(&["--section", "again"]),
            add_with(&["s:b"]),
            add_with(&["--sec", "x"]),
            argv(&["append", "s:a#h"]),
            append_with(&["--section", "H"]),
            append_with(&["--help"]),
            append_with(&["--body-file", "c.md"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
