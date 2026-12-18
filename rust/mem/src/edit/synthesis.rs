//! Mirrors `memory_cli/commands/synthesis.py` (`cmd_synthesis`, for `new`, `add`, `append`, `edit`, `attach`, `list`,
//! `topics`, `rename`, `remove`, `detach` and `refs`).
//!
//! `mem [--root ROOT] synthesis new --title T --topics A,B --slug S [--summary-file PATH] [--owner-approved]`,
//! `mem synthesis list [--topic ID]` and `mem synthesis topics s:HANDLE ID,ID` (two words, no option), and
//! `mem synthesis add s:HANDLE --section HEADING --body-file PATH [--origin ORIGIN] [--owner-approved]` (`--origin`
//! only chooses the origin of the note the note options write: alone it changes nothing; with all five note options,
//! `--note-slug`, `--note-claim`, `--note-body-file` (a file), `--confidence` and `--level`, the note is written with
//! the section; some of them but not all is Python's usage error),
//! `mem synthesis append s:HANDLE#SECTION --body-file PATH [--owner-approved]`, `mem synthesis edit
//! s:HANDLE#SECTION --body-file PATH [--shrink] [--drop-references] [--owner-approved]`, `mem synthesis refs s:HANDLE
//! --file PATH` and `mem synthesis attach NOTE
//! s:HANDLE#SECTION` (two words, empty or not, no option; `mem_core::notes::attach_note`), `rename s:HANDLE#SECTION HEADING
//! [--owner-approved]`, `remove s:HANDLE#SECTION` and `detach NOTE` (their words and nothing else), native with each option given once,
//! spelled in full, its value in the next word and not starting with a dash (`--body-file -` and `--summary-file -` are the values that may,
//! standard input: read whole after the decisions that need no body; a deferral after the read hands the bytes to `mem-py`, `stdin.rs`). The
//! other options (the note options of `add` in a form `parse` does not read, named in the hand-over by `left_to_python`), a repeated, missing, unknown or abbreviated option, a
//! `=` form and `--help` go to `mem-py` unchanged, and so does what
//! `mem_core::notes::{new_synthesis, write_part}` cannot judge as Python does (`write_part` answers its refusals itself): the
//! decision is made before the first write.

use crate::cli::{Handled, OrDefer};
use crate::{cli, stdin};
use mem_core::config::{self, Env};
use mem_core::memories::{Deferral, Kind, Outcome};
use mem_core::notes::{
    AttachRequest, DetachRequest, Lifted, NewSynthesisRequest, NoteRequest, PartRequest,
    RefsRequest, SectionAction, SectionRequest, TopicsRequest, Verb, attach_note, change_refs,
    detach_note, list_syntheses, new_synthesis, replace_topics, restructure_section, write_part,
};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The verbs `parse` matches.
const VERBS: [&str; 11] = [
    "new", "add", "append", "attach", "list", "topics", "rename", "remove", "detach", "edit",
    "refs",
];
const NEW_OPTIONS: [&str; 4] = ["title", "topics", "slug", "summary-file"];
const ORIGINS: [&str; 3] = ["literature", "research", "experience"];
const CONFIDENCES: [&str; 3] = ["low", "medium", "high"];
const LEVELS: [&str; 6] = [
    "basic",
    "beginner",
    "intermediate",
    "advanced",
    "expert",
    "niche",
];
/// The options of `add` that write the note summarizing the section.
const NOTE_OPTIONS: [&str; 5] = [
    "--note-slug",
    "--note-claim",
    "--note-body-file",
    "--confidence",
    "--level",
];

const NOTE_OPTIONS_TOGETHER: &str =
    "--note-slug, --note-claim, --note-body-file, --confidence and --level go together";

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
    /// `rename s:HANDLE#SECTION HEADING [--owner-approved]` (`Some(heading)`) and `remove s:HANDLE#SECTION` (`None`).
    Section {
        target: &'a str,
        heading: Option<&'a str>,
        approved: bool,
    },
    /// `detach NOTE`.
    Detach(&'a str),
    /// `refs s:HANDLE --file PATH`.
    Refs {
        target: &'a str,
        file: &'a str,
    },
    /// `add` with some of the five note options, not all: Python's usage error, after the sandbox and the store.
    /// The files are the `*_file` options the sandbox judges first.
    NoteOptionsRefused(Vec<(&'static str, &'a str)>),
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
    /// `edit --shrink` and `--drop-references`.
    lifted: Lifted,
    /// `add` with the five note options given a value.
    note: Option<NoteWords<'a>>,
}

/// The note options of an `add` that writes the note with its section.
struct NoteWords<'a> {
    slug: &'a str,
    claim: &'a str,
    body_file: &'a str,
    confidence: &'a str,
    level: &'a str,
    origin: Option<&'a str>,
}

/// The options of a call that name a value (each at most once, spelled in full) and the words that are no option.
struct Options<'a> {
    given: Vec<(&'a str, &'a str)>,
    plain: Vec<&'a str>,
    /// The flags (no value) of the call, each given once.
    flags: Vec<&'a str>,
    approved: bool,
}

impl<'a> Options<'a> {
    /// `None` for a repeated, unknown, abbreviated or `=` option, a value that starts with a dash or is missing.
    /// `valued` take a value; `flags` take none.
    fn read(words: &'a [OsString], path: &[&str], valued: &[&str], flags: &[&str]) -> Option<Self> {
        let dashed = |text: &str| cli::is_dash_value(path, text);
        let mut options = Options {
            given: Vec::new(),
            plain: Vec::new(),
            flags: Vec::new(),
            approved: false,
        };
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let word = word.to_str()?;
            let Some(name) = word.strip_prefix("--") else {
                (!word.starts_with('-') || dashed(word)).then_some(())?;
                options.plain.push(word);
                continue;
            };
            if name == "owner-approved" {
                if std::mem::replace(&mut options.approved, true) {
                    return None;
                }
                continue;
            }
            if flags.contains(&name) {
                (!options.flags.contains(&name)).then_some(())?;
                options.flags.push(name);
                continue;
            }
            let value = words.next()?.to_str().filter(|text| {
                !text.starts_with('-')
                    || (*text == "-" && matches!(name, "body-file" | "summary-file"))
                    || dashed(text)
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
    let verb_name = verb.to_str()?;
    let path = ["synthesis", verb_name];
    match verb_name {
        "new" => {
            let read = Options::read(options, &path, &NEW_OPTIONS, &[])?;
            read.plain.is_empty().then_some(())?;
            Some(Call::New(NewWords {
                title: read.find("title")?,
                topics: read.find("topics")?,
                slug: read.find("slug")?,
                summary_file: read.find("summary-file"),
                approved: read.approved,
            }))
        }
        "add" => parse_add(options, &path),
        "append" => part(
            Verb::Append,
            &Options::read(options, &path, &["body-file"], &[])?,
        ),
        "attach" => {
            let words: Vec<&str> = options.iter().map(|w| w.to_str()).collect::<Option<_>>()?;
            let &[note, target] = words.as_slice() else {
                return None;
            };
            let plain = |w: &str| !w.starts_with('-');
            (plain(note) && plain(target)).then_some(Call::Attach(note, target))
        }
        "list" => {
            let read = Options::read(options, &path, &["topic"], &[])?;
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
        "rename" => {
            let read = Options::read(options, &path, &[], &[])?;
            let &[target, heading] = read.plain.as_slice() else {
                return None;
            };
            Some(Call::Section {
                target,
                heading: Some(heading),
                approved: read.approved,
            })
        }
        "remove" | "detach" => {
            let read = Options::read(options, &path, &[], &[])?;
            let &[word] = read.plain.as_slice() else {
                return None;
            };
            (!read.approved).then_some(())?;
            Some(if verb.to_str()? == "remove" {
                Call::Section {
                    target: word,
                    heading: None,
                    approved: false,
                }
            } else {
                Call::Detach(word)
            })
        }
        "edit" => part(
            Verb::Edit,
            &Options::read(
                options,
                &path,
                &["body-file"],
                &["shrink", "drop-references"],
            )?,
        ),
        "refs" => {
            let read = Options::read(options, &path, &["file"], &[])?;
            let &[target] = read.plain.as_slice() else {
                return None;
            };
            (!read.approved).then_some(())?;
            Some(Call::Refs {
                target,
                file: read.find("file")?,
            })
        }
        _ => None,
    }
}

/// The note options of an `add`: none given (`Ok(None)`), all five with a value Python's parser accepts
/// (`Ok(Some)`), or any other shape, which Python refuses or words itself (`Err`). `--origin` alone changes nothing.
fn note_words<'a>(read: &Options<'a>) -> Result<Option<NoteWords<'a>>, ()> {
    let value = |name| read.find(name);
    let names = [
        "note-slug",
        "note-claim",
        "note-body-file",
        "confidence",
        "level",
    ];
    if names.iter().all(|name| value(name).is_none()) {
        return Ok(None);
    }
    let [slug, claim, body_file, confidence, level] =
        names.map(|name| value(name).filter(|v| !v.is_empty()));
    let note = || {
        Some(NoteWords {
            slug: slug?,
            claim: claim?,
            body_file: body_file?,
            confidence: confidence.filter(|v| CONFIDENCES.contains(v))?,
            level: level.filter(|v| LEVELS.contains(v))?,
            origin: value("origin"),
        })
    };
    note().map(Some).ok_or(())
}

/// `add`: its options, and the note options that go with them.
fn parse_add<'a>(options: &'a [OsString], path: &[&str]) -> Option<Call<'a>> {
    let read = Options::read(
        options,
        path,
        &[
            "section",
            "body-file",
            "origin",
            "note-slug",
            "note-claim",
            "note-body-file",
            "confidence",
            "level",
        ],
        &[],
    )?;
    read.find("origin")
        .is_none_or(|origin| ORIGINS.contains(&origin))
        .then_some(())?;
    let note = note_words(&read).ok()?;
    let Some(Call::Part(mut words)) = part(Verb::Add, &read) else {
        return None;
    };
    words.note = note;
    Some(Call::Part(words))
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
        lifted: Lifted {
            shrink: read.flags.contains(&"shrink"),
            drop_references: read.flags.contains(&"drop-references"),
        },
        note: None,
    }))
}

/// The value `option` last has among `rest`, when it has one.
fn last_value<'a>(rest: &'a [OsString], option: &str) -> Option<&'a OsString> {
    let at = rest.iter().rposition(|word| word == option)?;
    rest.get(at + 1)
}

/// How many of the five note options of an `add` carry a value (Python tests their truth).
fn filled_note_options(rest: &[OsString]) -> usize {
    NOTE_OPTIONS
        .iter()
        .filter(|option| last_value(rest, option).is_some_and(|value| !value.is_empty()))
        .count()
}

/// Whether the words are an `add` that argparse reads, with some of the note options and not all: the refusal
/// `_synthesis_one_call` gives, answered here once the sandbox and the store have had their say.
fn note_options_refusal<'a>(rest: &'a [OsString], held: &Deferral) -> Option<Call<'a>> {
    if held.kind != Kind::Unported || rest.first().is_none_or(|verb| verb != "add") {
        return None;
    }
    if !(1..NOTE_OPTIONS.len()).contains(&filled_note_options(rest)) {
        return None;
    }
    let mut files = Vec::new();
    for (key, option) in [
        ("body_file", "--body-file"),
        ("note_body_file", "--note-body-file"),
    ] {
        if let Some(value) = last_value(rest, option) {
            files.push((key, value.to_str()?));
        }
    }
    Some(Call::NoteOptionsRefused(files))
}

/// The hand-over for words `parse` did not read, for `add` with all five note options given a value: a section
/// added together with its note in a form `parse` does not read. Any other verb or line keeps the classifier's answer.
fn left_to_python(rest: &[OsString], held: Deferral) -> Deferral {
    let all = filled_note_options(rest) == NOTE_OPTIONS.len();
    if held.kind == Kind::Unported && rest.first().is_some_and(|verb| verb == "add") && all {
        return Deferral::new(
            Kind::Unported,
            "a section added with its note in a form this port does not read",
        );
    }
    held
}

/// The files the call names, for the sandbox.
fn sandbox_files<'a>(call: &Call<'a>) -> Vec<(&'static str, &'a str)> {
    match call {
        Call::New(words) => words
            .summary_file
            .map(|file| ("summary_file", file))
            .into_iter()
            .collect(),
        Call::Part(words) => [("body_file", words.body_file)]
            .into_iter()
            .chain(
                words
                    .note
                    .as_ref()
                    .map(|note| ("note_body_file", note.body_file)),
            )
            .collect(),
        Call::Refs { file, .. } => vec![("file", file)],
        Call::NoteOptionsRefused(files) => files.clone(),
        _ => Vec::new(),
    }
}

/// The store of the call: `list` only reads it, every other verb writes (`_SYNTHESIS_WRITES`).
fn store_for(call: &Call, root_arg: Option<&str>, env: &Env) -> Result<PathBuf, Handled> {
    if matches!(call, Call::List(_)) {
        cli::store_folder_refusing(root_arg, env)
    } else {
        cli::writable_store_folder(root_arg, env, "synthesis")
    }
}

/// `add`, `append` and `edit`: the words as the request of `write_part`.
fn write_words(
    words: &PartWords,
    (env, root, cwd): (&Env, &PathBuf, Option<&Path>),
    today: &str,
) -> Outcome {
    write_part(&PartRequest {
        env,
        store: Some(root),
        cwd,
        verb: words.verb,
        target: words.target,
        heading: words.heading,
        body_file: words.body_file,
        stdin: &|| stdin::python_text(stdin::read_all()?, env),
        approved: words.approved,
        lifted: words.lifted,
        note: words.note.as_ref().map(|note| NoteRequest {
            slug: note.slug,
            claim: note.claim,
            body_file: note.body_file,
            confidence: note.confidence,
            level: note.level,
            origin: note.origin,
        }),
        today,
    })
}

/// The call the words ask for, including the `add` that Python refuses for its note options.
fn read_call(rest: &[OsString]) -> Result<Call<'_>, Deferral> {
    parse(rest)
        .or_unparsed(&["synthesis"], rest)
        .or_else(|held| note_options_refusal(rest, &held).ok_or_else(|| left_to_python(rest, held)))
}

/// Runs `mem synthesis new`, `add` or `append` and returns its exit code; `None` when the call is not one this
/// binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["synthesis"]).or_not_mine()?;
    // Another module (integrate, split...) owns the other verbs: their hand-over reason must win. Keep in step
    // with the verbs `parse` matches (`VERBS`).
    if !rest
        .first()
        .and_then(|verb| verb.to_str())
        .is_some_and(|verb| VERBS.contains(&verb))
    {
        return cli::not_mine();
    }
    let call = read_call(rest)?;
    let env = Env::from_process();
    if let Err(done) = cli::sandbox_gate(&env, "synthesis", &sandbox_files(&call)) {
        return done;
    }
    let root = match store_for(&call, root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    if matches!(call, Call::NoteOptionsRefused(_)) {
        return Ok(cli::usage_refusal(NOTE_OPTIONS_TOGETHER));
    }
    if let Call::List(topic) = call {
        return cli::answer(list_syntheses(&root, topic));
    }
    let today = config::today(&env);
    let cwd = std::env::current_dir().ok();
    let outcome = match call {
        Call::New(words) => new_synthesis(&NewSynthesisRequest {
            env: &env,
            store: Some(&root),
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
            store: Some(&root),
            cwd: cwd.as_deref(),
            target,
            topics,
            today: &today,
        }),
        Call::List(_) | Call::NoteOptionsRefused(_) => return cli::not_mine(),
        Call::Refs { target, file } => change_refs(&RefsRequest {
            env: &env,
            store: Some(&root),
            cwd: cwd.as_deref(),
            target,
            file,
            today: &today,
            new_group: &cli::new_group,
        }),
        Call::Section {
            target,
            heading,
            approved,
        } => restructure_section(&SectionRequest {
            env: &env,
            store: Some(&root),
            cwd: cwd.as_deref(),
            action: heading.map_or(SectionAction::Remove, |heading| SectionAction::Rename {
                heading,
                approved,
            }),
            target,
            today: &today,
            new_group: &cli::new_group,
        }),
        Call::Detach(note) => detach_note(&DetachRequest {
            env: &env,
            store: Some(&root),
            cwd: cwd.as_deref(),
            note,
        }),
        Call::Attach(note, target) => attach_note(&AttachRequest {
            env: &env,
            store: Some(&root),
            cwd: cwd.as_deref(),
            note,
            target,
        }),
        Call::Part(words) => write_words(&words, (&env, &root, cwd.as_deref()), &today),
    };
    cli::answer(outcome)
}

#[cfg(test)]
mod tests {
    use super::{Call, NOTE_OPTIONS, left_to_python, note_options_refusal, parse};
    use crate::cli::argv;
    use mem_core::memories::{Deferral, Kind};
    use mem_core::notes::{Lifted, Verb};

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

    fn call_all(with: &dyn Fn(&[&str]) -> Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
        let all: Vec<&str> = NOTE_OPTIONS.iter().flat_map(|note| [*note, "x"]).collect();
        with(&all)
    }

    #[test]
    fn an_origin_alone_is_read_and_the_note_options_are_named_in_the_hand_over() {
        let with = |more: &[&str]| argv(&[&ADD[..], more].concat());
        assert!(parse(&with(&["--origin", "research"])).is_some());
        assert!(parse(&with(&["--origin", "dream"])).is_none());
        assert!(parse(&with(&["--origin"])).is_none());
        let unported = || Deferral::new(Kind::Unported, "generic");
        // a value outside the parser's choices, or the note body on standard input, stays with Python
        let call = call_all(&with);
        assert!(parse(&call).is_none());
        assert_eq!(
            left_to_python(&call, unported()).why,
            "a section added with its note in a form this port does not read"
        );
        for note in NOTE_OPTIONS {
            let call = with(&[note, "x"]);
            assert!(parse(&call).is_none(), "{note}");
            assert!(
                matches!(
                    note_options_refusal(&call, &unported()),
                    Some(Call::NoteOptionsRefused(_))
                ),
                "{note}"
            );
        }
        assert!(note_options_refusal(&call_all(&with), &unported()).is_none());
        let refused = Deferral::new(Kind::ByteExact, "usage");
        assert_eq!(
            left_to_python(&with(&["--level", "x"]), refused.clone()),
            refused
        );
        assert_eq!(
            left_to_python(&with(&["--bogus", "x"]), unported()).why,
            "generic"
        );
    }

    #[test]
    fn an_add_with_all_the_note_options_is_native_with_the_note_in_its_words() {
        let all = [
            "--note-slug",
            "n-s",
            "--note-claim",
            "C",
            "--note-body-file",
            "n.md",
            "--confidence",
            "high",
            "--level",
            "basic",
        ];
        let with = |more: &[&str]| argv(&[&ADD[..], &all[..], more].concat());
        let research = with(&["--origin", "research"]);
        let Some(Call::Part(parsed)) = parse(&research) else {
            panic!("native");
        };
        let note = parsed.note.expect("the note");
        assert_eq!(
            (note.slug, note.claim, note.body_file),
            ("n-s", "C", "n.md")
        );
        assert_eq!(
            (note.confidence, note.level, note.origin),
            ("high", "basic", Some("research"))
        );
        assert!(
            matches!(parse(&with(&[])), Some(Call::Part(w)) if w.note.as_ref().is_some_and(|n| n.origin.is_none()))
        );
        for other in [
            argv(&[&ADD[..], &all[..8]].concat()),
            argv(&[&ADD[..], &all[..], &["--level", "basic"]].concat()),
            argv(
                &[
                    &ADD[..],
                    &["--note-slug", "", "--note-claim", "C"],
                    &all[4..],
                ]
                .concat(),
            ),
            argv(&[&ADD[..], &["--note-body-file", "-"], &all[..4], &all[6..]].concat()),
            with(&["--origin", "dream"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
        let confidence = argv(
            &[
                &ADD[..],
                &all[..6],
                &["--confidence", "sure", "--level", "basic"],
            ]
            .concat(),
        );
        assert!(parse(&confidence).is_none());
    }

    #[test]
    fn only_add_has_note_options() {
        let unported = || Deferral::new(Kind::Unported, "generic");
        let call = argv(&[&APPEND[..], &["--level", "basic"]].concat());
        assert_eq!(left_to_python(&call, unported()).why, "generic");
    }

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
    fn a_rename_a_removal_and_a_detach_are_native_with_their_words_and_nothing_else() {
        let rename = argv(&["rename", "--owner-approved", "s:a#h", "New heading"]);
        assert!(matches!(
            parse(&rename),
            Some(Call::Section {
                target: "s:a#h",
                heading: Some("New heading"),
                approved: true
            })
        ));
        let plain = argv(&["rename", "s:a#h", ""]);
        assert!(matches!(
            parse(&plain),
            Some(Call::Section {
                heading: Some(""),
                approved: false,
                ..
            })
        ));
        let remove = argv(&["remove", "s:a#h"]);
        assert!(matches!(
            parse(&remove),
            Some(Call::Section {
                target: "s:a#h",
                heading: None,
                approved: false
            })
        ));
        assert!(matches!(
            parse(&argv(&["detach", "lru"])),
            Some(Call::Detach("lru"))
        ));
        for other in [
            argv(&["rename", "s:a#h"]),
            argv(&["rename", "s:a#h", "H", "extra"]),
            argv(&["rename", "s:a#h", "-H"]),
            argv(&[
                "rename",
                "s:a#h",
                "H",
                "--owner-approved",
                "--owner-approved",
            ]),
            argv(&["rename", "s:a#h", "H", "--owner-approved=1"]),
            argv(&["remove"]),
            argv(&["remove", "s:a#h", "--owner-approved"]),
            argv(&["remove", "s:a#h", "s:a#i"]),
            argv(&["detach", "lru", "--owner-approved"]),
            argv(&["detach", "-h"]),
            argv(&["detach"]),
            argv(&["edit", "s:a#h"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }

    #[test]
    fn an_edit_is_native_with_its_guards_lifted_by_flags_given_once() {
        let edit = argv(&[
            "edit",
            "--drop-references",
            "s:a#h",
            "--body-file",
            "b.md",
            "--shrink",
        ]);
        let Some(Call::Part(parsed)) = parse(&edit) else {
            panic!("native");
        };
        assert_eq!(parsed.verb, Verb::Edit);
        assert!(parsed.lifted.shrink && parsed.lifted.drop_references);
        let plain = argv(&["edit", "s:a#h", "--body-file", "-", "--owner-approved"]);
        assert!(
            matches!(parse(&plain), Some(Call::Part(w)) if w.approved && w.lifted == Lifted::default())
        );
        for other in [
            argv(&[
                "edit",
                "s:a#h",
                "--body-file",
                "b.md",
                "--shrink",
                "--shrink",
            ]),
            argv(&["edit", "s:a#h", "--body-file", "b.md", "--shrink=1"]),
            argv(&["edit", "s:a#h", "--body-file", "b.md", "--shr"]),
            argv(&["append", "s:a#h", "--body-file", "b.md", "--shrink"]),
            argv(&["edit", "s:a#h", "--body-file", "--shrink"]),
            argv(&["edit", "--body-file", "b.md"]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }

    #[test]
    fn a_refs_call_is_native_with_its_target_and_file() {
        let call = argv(&["refs", "--file", "p.txt", "s:a"]);
        assert!(matches!(
            parse(&call),
            Some(Call::Refs {
                target: "s:a",
                file: "p.txt"
            })
        ));
        for other in [
            argv(&["refs", "s:a"]),
            argv(&["refs", "--file", "p.txt"]),
            argv(&["refs", "s:a", "s:b", "--file", "p.txt"]),
            argv(&["refs", "s:a", "--file", "p.txt", "--owner-approved"]),
            argv(&["refs", "s:a", "--file", "p.txt", "--file", "q.txt"]),
            argv(&["refs", "s:a", "--file=p.txt"]),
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
