//! `mem new TYPE ...` (`commands/edit.py` `cmd_new`, `new_note`, `_new_report`): a note made from its template.
//!
//! Native for the three types written by flags alone. The steps: the decisions (scans of the texts, the plan in
//! `plan.rs`, the paths, the hints that need a read of the store) come first and any of them can hand the call to
//! Python; the writes follow in Python's order (the forbidden-terms list when there was none, the folder, the note,
//! the index blocks); the hints that depend on the written store come last. `--body-file`, `--part-of` and a
//! refusal of Python's go to Python; so does a knowledge note in a store that has syntheses (the covering hint).
//! Python takes no write lock and logs no usage line for this command.

mod plan;

use self::plan::{Args, plan};
use super::discover::{read_text, split};
use super::find::Filters;
use super::meta::title;
use super::search::Corpus;
use super::topics::Topics;
use super::{check_index, render_pending};
use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, defer, done, screen, tokenize};
use crate::platform::safe_io;
use std::path::Path;

const STORE_MARKER: &str = "mem-store.yaml";
const SIMILAR_LIMIT: usize = 3;
/// The options whose text the secret scan reads (`year` and the slug are not among them).
const SECRET_FIELDS: [&str; 9] = [
    "title",
    "author",
    "kind",
    "level",
    "url",
    "claim",
    "confidence",
    "origin",
    "question",
];
/// The options whose text the forbidden-terms scan reads, before the slug.
const TERM_FIELDS: [&str; 5] = ["title", "claim", "url", "question", "author"];

/// What the call asks: the type, every option by name and the day.
pub struct Request<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    pub kind: &'a str,
    pub fields: &'a [(&'a str, &'a str)],
    pub approved: bool,
    pub today: &'a str,
}

/// The words of the hint that names the similar notes, when the new note has a title to search with.
fn similar_query<'a>(kind: &str, args: &Args<'a>) -> Option<&'a str> {
    let query = match kind {
        "knowledge" => args.find("claim"),
        "literature" => args.find("title"),
        _ => None,
    };
    query.filter(|text| !tokenize(text).is_empty())
}

/// The hint lines that look at the store after the write; empty when Python would print none.
fn similar_hint(root: &Path, query: &str, rel: &str) -> String {
    let Ok((corpus, _)) = Corpus::build(root, &Filters::default()) else {
        return String::new();
    };
    let found: Vec<String> = corpus
        .rank(query, SIMILAR_LIMIT + 1)
        .into_iter()
        .filter(|hit| hit.note.rel != rel)
        .take(SIMILAR_LIMIT)
        .map(|hit| {
            format!(
                "similar: {}\t{:.2}\t{}\n",
                hit.note.rel,
                hit.score,
                title(hit.note)
            )
        })
        .collect();
    if found.is_empty() {
        return String::new();
    }
    let lead =
        "Similar notes exist: link them, or edit the existing note if it states the same claim.\n";
    format!("{lead}{}", found.concat())
}

fn research_hint(rel: &str) -> String {
    let folder = rel.split('/').nth(1).unwrap_or_default();
    format!(
        "An investigation with its own material lives on a branch (ADR 0006): before committing, git switch -c research/{folder} (uncommitted files move with you); add literature and knowledge notes on main, then merge main into it.\n"
    )
}

/// The decisions that need the store: the topics, the template, the paths, the index, the hint corpus. `Defer`
/// when Python must answer; nothing has been written.
fn decide(call: &Request, root: &Path, args: &Args) -> Result<plan::Plan, Outcome> {
    let known = Topics::load(root).or_else(|_| defer("topics Python words itself"))?;
    let template = root.join("templates").join(format!("{}.md", call.kind));
    let body = read_text(&template)
        .ok()
        .and_then(|text| split(&text).ok())
        .map_or_else(
            || defer("a template that cannot be read"),
            |(_, body, _)| Ok(body),
        )?;
    let planned = plan(call.kind, args, &known, &body, call.today).or_else(defer)?;
    let target = root.join(&planned.rel);
    let folder = target.parent().unwrap_or(root);
    let folder_ok = match std::fs::symlink_metadata(folder) {
        Ok(meta) => meta.is_dir(),
        Err(_) => folder.parent().is_some_and(files::is_dir),
    };
    let research_folder_taken =
        call.kind == "research" && std::fs::symlink_metadata(folder).is_ok();
    if !folder_ok || research_folder_taken || std::fs::symlink_metadata(&target).is_ok() {
        return defer("a path Python refuses or cannot make");
    }
    if call.kind == "knowledge" && std::fs::symlink_metadata(root.join("syntheses")).is_ok() {
        return defer("a store with syntheses: the covering hint is Python's");
    }
    if check_index(root).is_err() {
        return defer("an index Python words itself");
    }
    if similar_query(call.kind, args).is_some()
        && !Corpus::build(root, &Filters::default()).is_ok_and(|(_, warnings)| warnings.is_empty())
    {
        return defer("notes Python skips with a warning");
    }
    Ok(planned)
}

/// Runs `mem new`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn new_note(call: &Request) -> Outcome {
    let Some(root) = call
        .store
        .filter(|s| s.is_dir() && s.join(STORE_MARKER).is_file())
    else {
        return Outcome::Defer("no writable store".to_owned());
    };
    let args = Args(call.fields);
    let secret: Vec<&str> = SECRET_FIELDS
        .iter()
        .filter_map(|n| args.find(n))
        .chain([""])
        .collect();
    let terms: Vec<&str> = TERM_FIELDS
        .iter()
        .filter_map(|n| args.find(n))
        .chain(args.find("slug"))
        .chain([""])
        .collect();
    let screened = match screen(call.env, (&secret, &terms), "note", true, call.approved) {
        Ok(screened) => screened,
        Err(outcome) => return outcome,
    };
    let planned = match decide(call, root, &args) {
        Ok(planned) => planned,
        Err(outcome) => return outcome,
    };
    if let Err(outcome) = screened.make_list() {
        return outcome;
    }
    write_and_report(call, root, &args, &planned)
}

fn failed(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 1)
}

/// The side effects in Python's order and what the command then says.
fn write_and_report(call: &Request, root: &Path, args: &Args, planned: &plan::Plan) -> Outcome {
    let target = root.join(&planned.rel);
    let folder = target.parent().unwrap_or(root);
    if let Err(error) = std::fs::create_dir_all(folder) {
        return failed(&files::io_error(folder, &error).message);
    }
    if let Err(error) = safe_io::replace_file(&target, planned.text.as_bytes(), None) {
        return failed(&files::io_error(&target, &error).message);
    }
    // Python words only a refused render (`FrontmatterError`) as "created but"; a failed write is its `OSError`.
    match render_pending(root) {
        Err(stop) => {
            let why = match stop {
                super::Stop::Message(message) => message,
                super::Stop::Unsupported => "the index cannot be rebuilt".to_owned(),
            };
            return failed(&format!(
                "{} was created but the index was not updated ({why}): fix it, then run mem index",
                planned.rel
            ));
        }
        Ok(rendered) => {
            if let Err(message) = rendered.write() {
                return failed(&message);
            }
        }
    }
    let hints = match (call.kind, similar_query(call.kind, args)) {
        ("research", _) => research_hint(&planned.rel),
        (_, Some(query)) => similar_hint(root, query, &planned.rel),
        _ => String::new(),
    };
    done(format!("{}\n", planned.rel), hints, 0)
}
