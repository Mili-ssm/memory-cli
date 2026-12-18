//! `mem new TYPE ...` (`commands/edit.py` `cmd_new`, `new_note`, `_new_report`): a note made from its template.
//!
//! Native for the three types written by flags alone. The steps: the decisions (scans of the texts, the plan in
//! `plan.rs`, the paths, the hints that need a read of the store) come first and any of them can hand the call to
//! Python; the writes follow in Python's order (the forbidden-terms list when there was none, the folder, the note,
//! the index blocks; an index Python refuses once the note is written is answered with its "created but" text, one
//! only Python can word goes to Python); the hints that depend on the written store come last. A taken research folder or note path
//! is answered here as Python words it (after the term list is made, before any other write); every other refusal
//! of Python's goes to Python. `--body-file` (a file or standard input, read as `synthesis add` reads its text)
//! replaces the template body (a body Python refuses, whether unreadable, blank or fenced, is refused here as it words
//! it; one only Python can read goes to Python); the call then also lists the check problems of the new note, so the store must be one
//! `check` judges as Python does before the write. A knowledge note in a store with syntheses names those that
//! cover its topics. `--part-of s:HANDLE#SECTION` (knowledge notes) writes the link and the stamp of the section,
//! then restamps the note for the part's own references as Python does (a second write, after the index). A
//! reference that names no section, an unknown synthesis or section, and a synthesis whose load failure the port
//! words for certain (`synthesis/link.rs` `broken_reason`) are refused as Python words them (exit 1, after the
//! forbidden-terms list is made); every other reference goes to Python. Python takes no write lock and logs no
//! usage line for this command.

mod plan;
mod section_note;

use self::plan::{Args, Refused, listed_topics, plan};
pub(in crate::notes) use self::section_note::{
    Held, NoteFields, Prepared, Section, prepare, reason, write as write_section_note,
};
use super::check::{check, text_is_judged};
use super::discover::{read_text, split};
use super::find::Filters;
use super::meta::title;
use super::rename::refused;
use super::search::Corpus;
use super::synthesis::{
    Entry, Unlinked, Unread, body_text, entries, fingerprint, note_fingerprint, section_ref,
};
use super::topics::Topics;
use super::{Stop, check_index_after, render_pending};
use crate::config::Env;
use crate::files;
use crate::frontmatter::set_field;
use crate::memories::{
    Outcome, Screened, defer_byte_exact, defer_unported, done, screen_refusing, tokenize,
    writable_store,
};
use crate::platform::safe_io;
use crate::yaml::Value;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::Path;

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
    /// `--body-file`: a path, or `-` for standard input.
    pub body_file: Option<&'a str>,
    /// Reads standard input as Python does, for a body file `-`; `None` when the caller cannot vouch for the text.
    pub stdin: &'a dyn Fn() -> Option<String>,
    /// `--part-of`: the reference of the synthesis section the note summarizes.
    pub part_of: Option<&'a str>,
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

/// `_new_covering_hint`: the syntheses that list one of the note's own topics, by handle. `None` when this port
/// cannot read a synthesis as Python does.
fn covering_hint(root: &Path, known: &Topics, topics: &str) -> Option<String> {
    let own = known.leaves(&listed_topics(topics));
    let loaded = entries(root).ok()?;
    let mut hint = String::new();
    for syn in loaded
        .iter()
        .filter_map(|entry| match entry {
            Entry::Loaded(syn) => Some(syn),
            Entry::Broken { .. } => None,
        })
        .filter(|syn| own.iter().any(|t| syn.topics.iter().any(|s| s == t)))
    {
        let _ = writeln!(
            hint,
            "mem: s:{} ({}) covers this topic; a curation pass can attach this note to it (mem curate --notes).",
            syn.handle, syn.title
        );
    }
    Some(hint)
}

/// `_new_check_hint`: the check problems of the new note, after the write.
fn check_hint(root: &Path, rel: &str) -> String {
    // `decide` saw the store judged; a note made by this port adds nothing `check` reads differently.
    let Ok(problems) = check(root) else {
        return String::new();
    };
    let found: Vec<String> = problems
        .iter()
        .filter(|p| p.path == rel)
        .map(|p| format!("{p}\n"))
        .collect();
    if found.is_empty() {
        return String::new();
    }
    format!(
        "check: {} problems in {rel}:\n{}",
        found.len(),
        found.concat()
    )
}

fn research_hint(rel: &str) -> String {
    let folder = rel.split('/').nth(1).unwrap_or_default();
    format!(
        "An investigation with its own material lives on a branch (ADR 0006): before committing, git switch -c research/{folder} (uncommitted files move with you); add literature and knowledge notes on main, then merge main into it.\n"
    )
}

/// What the decisions give: the plan, the hint that names the syntheses covering the note's topics and, for a note
/// whose stamp the part's references change, its text once restamped.
struct Decided {
    plan: plan::Plan,
    covering: String,
    restamped: Option<String>,
}

/// What the decisions end in: the note to write, or the refusal Python words (exit 1) once its scans have passed.
enum Decision {
    Write(Decided),
    Refused(String),
}

/// `_note_refuse_existing`: the message when a research folder or the note's path is taken, as `Path.exists()`
/// sees them (links followed). A link to nothing is refused too: Python writes through it, but a link in a store does
/// not read the same on every OS. `Err` for a path whose state this port cannot read as Python does.
fn refused_existing(root: &Path, kind: &str, rel: &str) -> Result<Option<String>, Outcome> {
    enum State {
        Free,
        Taken,
        Dangling,
    }
    let target = root.join(rel);
    let folder_rel = rel.rsplit_once('/').map_or("", |(folder, _)| folder);
    let state = |path: &Path| match std::fs::metadata(path) {
        Ok(_) => Ok(State::Taken),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(match std::fs::symlink_metadata(path) {
                Ok(_) => State::Dangling,
                Err(_) => State::Free,
            })
        }
        Err(_) => defer_unported("a path whose state Python words itself"),
    };
    let dangling = |what: &str| {
        format!("{what} is a link to nothing: remove the link, then run the command again")
    };
    if kind == "research" {
        match state(target.parent().unwrap_or(root))? {
            State::Taken => {
                return Ok(Some(format!(
                    "folder {folder_rel} already exists: choose another slug"
                )));
            }
            State::Dangling => return Ok(Some(dangling(folder_rel))),
            State::Free => {}
        }
    }
    Ok(match state(&target)? {
        State::Taken => Some(format!("{rel} already exists")),
        State::Dangling => Some(dangling(rel)),
        State::Free => None,
    })
}

/// `--part-of`: the section the note links to and the whole-part stamp `new_note` writes first.
struct Link {
    part_of: String,
    stamp: String,
    /// The text of the section, which the final stamp is computed from.
    text: String,
}

/// The link of `--part-of`; `None` when the call gives none, `Err` when the call ends here: handed to Python or refused
/// natively as Python words it.
fn link_of(
    root: &Path,
    part_of: Option<&str>,
    screened: &Screened,
) -> Result<Option<Link>, Outcome> {
    // Python reads an empty `--part-of` as none.
    let Some(reference) = part_of.filter(|reference| !reference.is_empty()) else {
        return Ok(None);
    };
    let linked = match section_ref(root, reference) {
        Ok(linked) => linked,
        Err(Unlinked::Defer(why)) => return defer_unported(why),
        // Python refuses (exit 1) after its scans, which have made the forbidden-terms list by then.
        Err(Unlinked::Refused(message)) => {
            screened.make_list()?;
            return Err(failed(&message));
        }
    };
    let stamp = fingerprint(&linked.text)
        .map_or_else(|| defer_unported("a part this port does not judge"), Ok)?;
    Ok(Some(Link {
        part_of: linked.part_of,
        stamp,
        text: linked.text,
    }))
}

/// The note once `new_note` has restamped it for the references of the part (`_new_write`): `None` when the stamp
/// stands.
fn restamped(link: &Link, planned: &plan::Plan) -> Result<Option<String>, Outcome> {
    // Python re-reads the note it wrote (BOM dropped, CRLF folded): the text in memory stands for it only when
    // that changes nothing.
    if planned.text.contains('\r') || planned.text.starts_with('\u{feff}') {
        return defer_unported("a note text Python reads differently from what it wrote");
    }
    let target = format!("../{}", planned.rel);
    let Some(stamp) = note_fingerprint(&link.text, &target) else {
        return defer_unported("a part this port does not judge");
    };
    if stamp == link.stamp {
        return Ok(None);
    }
    set_field(&planned.text, "part_of_hash", Some(&Value::Str(stamp)))
        .map(Some)
        .or_else(|_| defer_unported("a stamp Python writes in its own way"))
}

/// The decisions that need the store, whoever the note is for (`mem new`, the note of `synthesis add`): the topics,
/// the template, the paths, the index, the store `check` must judge. `Defer` when Python must answer; nothing has
/// been written.
fn judge(
    (kind, today): (&str, &str),
    root: &Path,
    args: &Args,
    (body, link): (Option<&str>, Option<&Link>),
) -> Result<Decision, Outcome> {
    let known = Topics::load(root).or_else(|_| defer_unported("topics Python words itself"))?;
    let template = root.join("templates").join(format!("{kind}.md"));
    let template_body = read_text(&template)
        .ok()
        .and_then(|text| split(&text).ok())
        .map_or_else(
            || defer_unported("a template that cannot be read"),
            |(_, body, _)| Ok(body),
        )?;
    let text_body = body.unwrap_or(&template_body);
    let planned = match plan(kind, args, &known, text_body, today) {
        Ok(planned) => planned,
        Err(Refused::Refuses(message)) => return Ok(Decision::Refused(message)),
        Err(Refused::Unjudged(why)) => return defer_unported(why),
    };
    if let Some(message) = refused_existing(root, kind, &planned.rel)? {
        return Ok(Decision::Refused(message));
    }
    let folder = root.join(&planned.rel);
    let folder = folder.parent().unwrap_or(root);
    let folder_ok = match std::fs::symlink_metadata(folder) {
        Ok(meta) => meta.is_dir(),
        Err(_) => folder.parent().is_some_and(files::is_dir),
    };
    if !folder_ok {
        return defer_unported("a folder Python cannot make or reaches through a link");
    }
    let restamped = link
        .map(|link| restamped(link, &planned))
        .transpose()?
        .flatten();
    if body.is_some() && (!text_is_judged(&planned.text) || check(root).is_err()) {
        return defer_unported("a store whose check Python words itself");
    }
    // Python writes first and refuses after (exit 1, "created but the index was not updated"): a refusal it words
    // is answered by the write path below; what only Python can word is handed over.
    let written = [(planned.rel.clone(), Some(planned.text.clone()))];
    if matches!(check_index_after(root, &written), Err(Stop::Unsupported)) {
        return defer_unported("an index this port does not judge");
    }
    Ok(Decision::Write(Decided {
        plan: planned,
        covering: String::new(),
        restamped,
    }))
}

/// [`judge`] and the decisions of the hints `mem new` prints: the syntheses that cover the note's topics and the
/// similar notes.
fn decide(
    call: &Request,
    root: &Path,
    args: &Args,
    (body, link): (Option<&str>, Option<&Link>),
) -> Result<Decision, Outcome> {
    let mut decided = match judge((call.kind, call.today), root, args, (body, link))? {
        Decision::Write(decided) => decided,
        refused @ Decision::Refused(_) => return Ok(refused),
    };
    if let ("knowledge", Some(topics), None) = (call.kind, args.find("topics"), link) {
        let known = Topics::load(root).or_else(|_| defer_unported("topics Python words itself"))?;
        decided.covering = covering_hint(root, &known, topics).map_or_else(
            || defer_unported("a synthesis Python reads differently"),
            Ok,
        )?;
    }
    if similar_query(call.kind, args).is_some()
        && !Corpus::build(root, &Filters::default()).is_ok_and(|(_, warnings)| warnings.is_empty())
    {
        return defer_byte_exact("notes Python skips with a warning");
    }
    Ok(Decision::Write(decided))
}

/// Runs `mem new`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn new_note(call: &Request) -> Outcome {
    let root = match writable_store(call.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let given = Args(call.fields);
    // `if args.body_file`: an empty path is no body.
    let body = match call.body_file.filter(|source| !source.is_empty()) {
        None => None,
        Some(source) => match body_text(source, call.stdin) {
            Ok(text) => Some(text),
            Err(Unread::Refused(message)) => return refused(&message),
            Err(Unread::Unjudged) => {
                return Outcome::unported("a body Python reads differently or refuses");
            }
        },
    };
    let secret: Vec<&str> = SECRET_FIELDS
        .iter()
        .filter_map(|n| given.find(n))
        .chain([body.as_deref().unwrap_or("")])
        .collect();
    let terms: Vec<&str> = TERM_FIELDS
        .iter()
        .filter_map(|n| given.find(n))
        .chain(given.find("slug"))
        .chain([body.as_deref().unwrap_or("")])
        .collect();
    let screened = match screen_refusing(call.env, (&secret, &terms), "note", true, call.approved) {
        Ok(screened) => screened,
        Err(outcome) => return outcome,
    };
    let link = match link_of(root, call.part_of, &screened) {
        Ok(link) => link,
        Err(outcome) => return outcome,
    };
    let mut fields = call.fields.to_vec();
    if let Some(link) = &link {
        fields.extend([
            ("part_of", link.part_of.as_str()),
            ("part_of_hash", link.stamp.as_str()),
        ]);
    }
    let args = Args(&fields);
    let decision = match decide(call, root, &args, (body.as_deref(), link.as_ref())) {
        Ok(decision) => decision,
        Err(outcome) => return outcome,
    };
    // Python makes the forbidden-terms list in its scan, before a refusal of the path.
    if let Err(outcome) = screened.make_list() {
        return outcome;
    }
    let decided = match decision {
        Decision::Write(decided) => decided,
        Decision::Refused(message) => return failed(&message),
    };
    write_and_report(call, root, &args, &decided, body.is_some())
}

fn failed(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 1)
}

/// The side effects in Python's order: the folder, the note, the index blocks, the restamp.
fn write_note(root: &Path, decided: &Decided) -> Result<(), Outcome> {
    write_note_saying(root, decided, |rel, why| {
        format!(
            "{rel} was created but the index was not updated ({why}): fix it, then run mem index"
        )
    })
}

/// [`write_note`] with the wording of a refused index render: a caller that removes the note again says so.
fn write_note_saying(
    root: &Path,
    decided: &Decided,
    index_refused: impl Fn(&str, &str) -> String,
) -> Result<(), Outcome> {
    let planned = &decided.plan;
    let target = root.join(&planned.rel);
    let folder = target.parent().unwrap_or(root);
    if let Err(error) = std::fs::create_dir_all(folder) {
        // Python's `Path.mkdir` fails with a Win32 error on Windows (`[WinError N]`).
        let error = if cfg!(windows) {
            files::Win32Error::wrap(error)
        } else {
            error
        };
        return Err(failed(&files::io_error(folder, &error).message));
    }
    if let Err(error) = safe_io::replace_file(&target, planned.text.as_bytes(), None) {
        return Err(failed(&files::io_error(&target, &error).message));
    }
    // Python words only a refused render (`FrontmatterError`) as "created but"; a failed write is its `OSError`.
    match render_pending(root) {
        Err(stop) => {
            let why = match stop {
                Stop::Message(message) => message,
                Stop::Unsupported => "the index cannot be rebuilt".to_owned(),
            };
            return Err(failed(&index_refused(&planned.rel, &why)));
        }
        Ok(rendered) => {
            if let Err(message) = rendered.write() {
                return Err(failed(&message));
            }
        }
    }
    if let Some(text) = &decided.restamped
        && let Err(error) = safe_io::replace_file(&target, text.as_bytes(), None)
    {
        return Err(failed(&files::io_error(&target, &error).message));
    }
    Ok(())
}

/// The side effects in Python's order and what the command then says.
fn write_and_report(
    call: &Request,
    root: &Path,
    args: &Args,
    decided: &Decided,
    has_body: bool,
) -> Outcome {
    let planned = &decided.plan;
    if let Err(outcome) = write_note(root, decided) {
        return outcome;
    }
    let checked = if has_body {
        check_hint(root, &planned.rel)
    } else {
        String::new()
    };
    let hints = match (call.kind, similar_query(call.kind, args)) {
        ("research", _) => research_hint(&planned.rel),
        (_, Some(query)) => similar_hint(root, query, &planned.rel),
        _ => String::new(),
    };
    done(
        format!("{}\n", planned.rel),
        format!("{}{checked}{hints}", decided.covering),
        0,
    )
}

#[cfg(test)]
mod tests;
