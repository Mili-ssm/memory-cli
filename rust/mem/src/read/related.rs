//! Mirrors `memory_cli/commands/read.py` (`cmd_related`).
//!
//! `mem related PATH`, native: the notes a note links to, the notes linking to it and its most similar notes, or with
//! `--unlinked-mentions` the notes that name it without linking. As `find.rs`: the binary prints only what the Python
//! engine prints, and any other call hands over to `mem-py` unchanged: an argument clap and argparse read differently,
//! a note whose YAML error Python words, and `--unlinked-mentions` over text with a character whose regex reading is
//! not reproduced (see `mem_core::notes::unlinked_mentions`). A store that is no folder is refused by
//! `cli::store_folder` as Python does. `Corpus::build` fails natively, with `mem: cannot relate: <message>` and
//! exit 1, only for the three messages of an unusable `topics.yaml` (missing or a folder, not a mapping, not UTF-8),
//! the same words and status as Python (compared in `tests/parity/test_related_cli.py`).
//!
//! Every line is gathered before any is written, so a call that turns out to need Python has printed nothing.

use super::args::{count, detail};
use crate::cli::{self, Parsed};
use crate::cli::{Handled, OrDefer};
use clap::{Arg, ArgAction, ArgMatches, Command, builder::PossibleValuesParser};
use mem_core::config::Env;
use mem_core::memories::{Deferral, tokenize};
use mem_core::notes::{
    self, Corpus, Detail, Filters, HitOptions, MentionUnsupported, Resolved, Stop, format_hit_with,
};
use std::ffi::OsString;
use std::path::Path;

const DEFAULT_LIMIT: usize = 5;
/// Notes an ambiguity refusal lists.
const AMBIGUOUS_LISTED: usize = 10;

fn command() -> Command {
    Command::new("related")
        .bin_name("mem related")
        .about("list a note's links, backlinks and most similar notes")
        .infer_long_args(true)
        .disable_version_flag(true)
        .arg(Arg::new("path").value_name("PATH").required(true))
        .arg(
            Arg::new("limit")
                .long("limit")
                .value_name("LIMIT")
                .help("print at most N similar notes (default: 5)"),
        )
        .arg(
            Arg::new("detail")
                .long("detail")
                .value_name("DETAIL")
                .value_parser(PossibleValuesParser::new([
                    "paths", "titles", "facts", "snippet", "summary",
                ]))
                .default_value("titles")
                .help(
                    "per result: path only, title, key facts, a matching line, or the lead section",
                ),
        )
        .arg(
            Arg::new("superseded")
                .long("superseded")
                .action(ArgAction::SetTrue)
                .help("also list notes that a unified note replaced"),
        )
        .arg(
            Arg::new("unlinked-mentions")
                .long("unlinked-mentions")
                .action(ArgAction::SetTrue)
                .help(
                    "print only the notes that name this one in their text without linking to it",
                ),
        )
}

/// A call `mem related` prints by itself.
struct Request {
    path: String,
    limit: usize,
    detail: Detail,
    superseded: bool,
    mentions: bool,
}

impl Request {
    /// `None` for a number Python reads differently.
    fn from_matches(matches: &ArgMatches) -> Option<Self> {
        Some(Self {
            path: matches.get_one::<String>("path")?.clone(),
            limit: count(matches.get_one("limit"), DEFAULT_LIMIT).filter(|n| *n >= 1)?,
            detail: detail(matches.get_one::<String>("detail")?),
            superseded: matches.get_flag("superseded"),
            mentions: matches.get_flag("unlinked-mentions"),
        })
    }
}

/// What `mem related WORDS...` asks, `None` when Python must answer it before any store is read.
fn plan(rest: &[OsString]) -> Option<Request> {
    match cli::parse(command(), &cli::plain_words(rest)?) {
        // clap words the help differently from argparse: Python prints it
        Parsed::Help(_) | Parsed::Defer => None,
        Parsed::Matches(matches) => Request::from_matches(&matches),
    }
}

/// What the command prints, stdout and stderr, and its exit status.
struct Printed {
    out: String,
    err: String,
    code: i32,
}

impl Printed {
    fn refuse(err: String) -> Self {
        Self {
            out: String::new(),
            err,
            code: 1,
        }
    }
}

/// Runs `mem related` and returns its exit code; `None` when the call is not one this binary prints by itself.
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (root_arg, rest) = cli::split_args(args, &["related"]).or_not_mine()?;
    let env = Env::from_process();
    let request = plan(rest).or_unparsed(&["related"], rest)?;
    let root = match cli::store_folder(root_arg, &env) {
        Ok(root) => root,
        Err(done) => return done,
    };
    let printed = answer(&root, &request)?;
    Ok(cli::finish(
        printed.out.as_bytes(),
        printed.err.as_bytes(),
        printed.code,
    ))
}

/// `cmd_related` over the store at `root`.
fn answer(root: &Path, request: &Request) -> Result<Printed, Deferral> {
    if request.path.starts_with("m:") {
        return Ok(Printed::refuse(
            "mem: related works on notes only; for a memory, search its words: mem search --scope memories \"<words>\"\n"
                .to_owned(),
        ));
    }
    let rel = match notes::resolve_note(root, &request.path, true) {
        Resolved::One(_, rel) => Some(rel),
        Resolved::None => None,
        Resolved::Many(found) => {
            let listed = found
                .iter()
                .take(AMBIGUOUS_LISTED)
                .fold(String::new(), |acc, rel| acc + rel + "\n");
            return Ok(Printed::refuse(format!(
                "ambiguous: {} matches {} notes:\n{listed}",
                request.path,
                found.len()
            )));
        }
    };
    let filters = Filters {
        superseded: request.superseded,
        ..Filters::default()
    };
    let (corpus, warnings) = match Corpus::build(root, &filters) {
        Ok(built) => built,
        Err(Stop::Message(message)) => {
            return Ok(Printed::refuse(format!("mem: cannot relate: {message}\n")));
        }
        Err(Stop::Unsupported) => {
            return cli::unported("a store content the loaders do not support");
        }
    };
    let mut err = warnings.iter().fold(String::new(), |acc, w| acc + w + "\n");
    let Some(rel) = rel.filter(|rel| corpus.notes.iter().any(|n| &n.rel == rel)) else {
        err.push_str("mem: not a note: ");
        err.push_str(&request.path);
        err.push('\n');
        return Ok(Printed::refuse(err));
    };
    let groups = groups(root, &corpus, &rel, request)?;
    let (out, footer) = render(&corpus, &rel, request, &groups);
    err.push_str(&footer);
    Ok(Printed { out, err, code: 0 })
}

/// The lists to print, by relation name.
fn groups<'a>(
    root: &Path,
    corpus: &'a Corpus,
    rel: &str,
    request: &Request,
) -> Result<Vec<(&'static str, Vec<&'a notes::Note>)>, Deferral> {
    if request.mentions {
        return match notes::unlinked_mentions(root, corpus, rel) {
            Ok(found) => Ok(vec![("mentions", found.unwrap_or_default())]),
            Err(MentionUnsupported) => {
                cli::unported("an unlinked-mentions search over text this port cannot match")
            }
        };
    }
    let related = notes::related(root, corpus, rel, request.limit)
        .unwrap_or_else(|| unreachable!("the note is in the corpus"));
    Ok(vec![
        ("links-to", related.links_to),
        ("linked-from", related.linked_from),
        ("similar", related.similar),
    ])
}

/// `_related_print`: the stdout lines and the stderr counts line.
fn render(
    corpus: &Corpus,
    rel: &str,
    request: &Request,
    groups: &[(&'static str, Vec<&notes::Note>)],
) -> (String, String) {
    let note = corpus.notes.iter().find(|n| n.rel == rel);
    let terms = note
        .map(notes::title_of)
        .map(|t| tokenize(&t))
        .unwrap_or_default();
    let weights = corpus.term_idf(&terms);
    let options = HitOptions {
        terms: &terms,
        weights: Some(&weights),
        ..HitOptions::default()
    };
    let mut out = String::new();
    for (relation, found) in groups {
        for other in found {
            let lines = format_hit_with(other, request.detail, &options);
            out.push_str(relation);
            out.push('\t');
            out.push_str(&lines.join("\n"));
            out.push('\n');
        }
    }
    let counts: Vec<String> = groups
        .iter()
        .map(|(relation, found)| format!("{relation}: {}", found.len()))
        .collect();
    (out, format!("{}\n", counts.join(" · ")))
}

#[cfg(test)]
mod tests;
