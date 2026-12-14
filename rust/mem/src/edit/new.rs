//! Mirrors `memory_cli/commands/edit.py` (`cmd_new`).
//!
//! `mem [--root ROOT] new TYPE OPTIONS`, native for `literature`, `knowledge` and `research` with every option the
//! type requires given once, spelled in full, its value in the next word and not starting with a dash, plus
//! `--owner-approved`, and optionally `--body-file` (a path, or `-` for standard input: read whole after the decisions
//! that need no body; a deferral after the read hands the bytes to `mem-py`, `stdin.rs`) and, for `knowledge`, `--part-of`
//! (a reference, given the same way). A choice outside the parser's list, a repeated, missing, unknown
//! or abbreviated option, a `=` form, `--help` and every refusal of Python's go to `mem-py` unchanged
//! (`mem_core::notes::new_note`): the decision is made before the first write.

use crate::cli::{Handled, OrDefer};
use crate::{cli, stdin};
use mem_core::config::{self, Env};
use mem_core::notes::{NewRequest, new_note};
use std::ffi::OsString;

const LEVELS: [&str; 6] = [
    "basic",
    "beginner",
    "intermediate",
    "advanced",
    "expert",
    "niche",
];
const KINDS: [&str; 7] = ["paper", "book", "article", "web", "talk", "repo", "dataset"];
const CONFIDENCE: [&str; 3] = ["high", "medium", "low"];
const ORIGINS: [&str; 3] = ["literature", "research", "experience"];

/// The options a type requires, and the list of values an option may take (none: any text).
fn required(kind: &str) -> Option<&'static [&'static str]> {
    match kind {
        "literature" => Some(&[
            "title", "author", "year", "kind", "level", "url", "topics", "slug",
        ]),
        "knowledge" => Some(&["slug", "claim", "topics", "confidence", "level", "origin"]),
        "research" => Some(&["slug", "title", "question", "topics"]),
        _ => None,
    }
}

fn choices(option: &str) -> Option<&'static [&'static str]> {
    match option {
        "kind" => Some(&KINDS),
        "level" => Some(&LEVELS),
        "confidence" => Some(&CONFIDENCE),
        "origin" => Some(&ORIGINS),
        _ => None,
    }
}

/// The type, the options by name and whether the owner approved; `None` for any other shape.
struct Words<'a> {
    kind: &'a str,
    fields: Vec<(&'a str, &'a str)>,
    body_file: Option<&'a str>,
    part_of: Option<&'a str>,
    approved: bool,
}

fn parse(rest: &[OsString]) -> Option<Words<'_>> {
    let (kind, options) = rest.split_first()?;
    let kind = kind.to_str()?;
    let wanted = required(kind)?;
    let mut words = Words {
        kind,
        fields: Vec::new(),
        body_file: None,
        part_of: None,
        approved: false,
    };
    let mut given = options.iter();
    while let Some(word) = given.next() {
        let name = word.to_str()?.strip_prefix("--")?;
        if name == "owner-approved" {
            if std::mem::replace(&mut words.approved, true) {
                return None;
            }
            continue;
        }
        let value = given.next()?.to_str().filter(|text| {
            !text.starts_with('-') || *text == "-" || cli::is_dash_value(&["new", kind], text)
        })?;
        if name == "body-file" {
            words.body_file.is_none().then_some(())?;
            words.body_file = Some(value);
            continue;
        }
        if name == "part-of" && kind == "knowledge" {
            words.part_of.is_none().then_some(())?;
            words.part_of = Some(value);
            continue;
        }
        let known = wanted.contains(&name) && words.fields.iter().all(|(seen, _)| *seen != name);
        let allowed = choices(name).is_none_or(|list| list.contains(&value));
        (known && allowed).then_some(())?;
        words.fields.push((name, value));
    }
    (words.fields.len() == wanted.len()).then_some(words)
}

/// Runs `mem new` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["new"]).or_not_mine()?;
    let words = parse(rest).or_unparsed(&["new"], rest)?;
    let env = Env::from_process();
    let url = words
        .fields
        .iter()
        .find(|(name, _)| *name == "url")
        .map_or("", |(_, value)| value);
    let body = words.body_file.unwrap_or("");
    let given: [(&str, &str); 2] = [("url", url), ("body_file", body)];
    if let Err(done) = cli::sandbox_gate(&env, "new", &given) {
        return done;
    }
    let root = match cli::writable_store_folder(root_arg, &env, "new") {
        Ok(root) => root,
        Err(done) => return done,
    };
    let today = config::today(&env);
    let request = NewRequest {
        env: &env,
        store: Some(&root),
        kind: words.kind,
        fields: &words.fields,
        body_file: words.body_file,
        part_of: words.part_of,
        stdin: &|| stdin::python_text(stdin::read_all()?, &env),
        approved: words.approved,
        today: &today,
    };
    cli::answer(new_note(&request))
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::cli::argv;

    const RESEARCH: [&str; 9] = [
        "research",
        "--slug",
        "s",
        "--title",
        "t",
        "--question",
        "q",
        "--topics",
        "a",
    ];

    const KNOWLEDGE: [&str; 13] = [
        "knowledge",
        "--slug",
        "s",
        "--claim",
        "c",
        "--topics",
        "a",
        "--confidence",
        "high",
        "--level",
        "basic",
        "--origin",
        "research",
    ];

    #[test]
    fn a_knowledge_note_may_name_the_part_it_belongs_to() {
        let call = argv(&[&KNOWLEDGE[..], &["--part-of", "s:a#b"]].concat());
        let parsed = parse(&call).expect("native");
        assert_eq!(parsed.part_of, Some("s:a#b"));
        assert_eq!(parsed.fields.len(), 6);
    }

    #[test]
    fn a_call_with_every_required_option_once_is_native() {
        let call = argv(&RESEARCH);
        let parsed = parse(&call).expect("native");
        assert_eq!(parsed.kind, "research");
        assert_eq!(parsed.fields.len(), 4);
    }

    #[test]
    fn a_body_file_is_a_path_or_standard_input() {
        for given in ["body.md", "-"] {
            let call = argv(&[&RESEARCH[..], &["--body-file", given]].concat());
            let parsed = parse(&call).expect("native");
            assert_eq!(parsed.body_file, Some(given));
            assert_eq!(parsed.fields.len(), 4);
        }
        assert_eq!(parse(&argv(&RESEARCH)).expect("native").body_file, None);
    }

    #[test]
    fn any_other_shape_goes_to_python() {
        let with = |more: &[&str]| argv(&[&RESEARCH[..], more].concat());
        for other in [
            argv(&[]),
            argv(&["other"]),
            argv(&RESEARCH[..8]),
            with(&["--body-file", "x", "--body-file", "y"]),
            with(&["--body-file", "-x"]),
            with(&["--body-file"]),
            with(&["--part-of", "x"]),
            argv(&[&KNOWLEDGE[..], &["--part-of", "x", "--part-of", "y"]].concat()),
            argv(&[&KNOWLEDGE[..], &["--part-of", "-x"]].concat()),
            argv(&[&KNOWLEDGE[..], &["--part-of"]].concat()),
            argv(&[&KNOWLEDGE[..], &["--part-of=x"]].concat()),
            with(&["--slug", "again"]),
            with(&["--owner-approved", "--owner-approved"]),
            with(&["--year", "2020"]),
            with(&["--title=x"]),
            argv(&[
                "research",
                "--slug",
                "-x",
                "--title",
                "t",
                "--question",
                "q",
                "--topics",
                "a",
            ]),
            argv(&[
                "knowledge",
                "--slug",
                "s",
                "--claim",
                "c",
                "--topics",
                "a",
                "--confidence",
                "sure",
                "--level",
                "basic",
                "--origin",
                "research",
            ]),
        ] {
            assert!(parse(&other).is_none(), "{other:?}");
        }
    }
}
