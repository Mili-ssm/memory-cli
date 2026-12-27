//! `mem unify KEEP OTHER... --body-file PATH [--owner-approved] [--drop]` (`commands/edit.py` `cmd_unify`,
//! `unify_notes`): the notes joined into the first one, which takes the new text, the union of the topics and the
//! lowest confidence; each other note gets `superseded_by` and stays as a file; every link to an other note
//! points at the kept one.
//!
//! The decisions come first and any of them can hand the call to Python: the text and its scans, the notes, the
//! new text of every file the unify edits, the problems the store has now, the files the log will hold. A
//! refusal Python words before it writes is answered here, with exit code 1 (the forbidden-terms list is made
//! first, as Python's scan makes it). The writes follow in Python's order, one by one: the edited files, the index,
//! then the check of the store: a problem the unify introduced, or a write that fails, puts every file back (the
//! undo) and refuses. The log and the usage line come last. A store whose index Python refuses is answered as Python answers it (the
//! problem the index raises after the edits, with the undo); only an index Python alone can word goes to Python.
//! Python takes no write lock for this command.
//!
//! The naming rules live in [`super::rename`], whose link rewrite, listings and log entries this command reuses.

use super::Note;
use super::Problem;
use super::Stop;
use super::answer::{reason, refused};
use super::check::{check, markdown_files};
use super::discover::{
    discover_notes, note_files, read_note, read_text, stat_raises, unlisted_folder,
};
use super::index::render_pending;
use super::meta::get;
use super::rename::links::link_edits_to;
use super::rename::{
    Held, NO_GROUP, UNRESOLVED, UNUSABLE_LOG, below, cannot, keep_listings, listings_of,
    locked_refusal, log_entries, no_original, put, read_held, unjudged,
};
use super::resolve::{Resolved, handle, resolve_note};
use super::search::exact_link_targets;
use super::stats::is_index_readme;
use super::synthesis::{Unread, body_text, log_is_usable};
use crate::config::Env;
use crate::files;
use crate::frontmatter::{self, set_field};
use crate::memories::{Outcome, done, screen_refusing, writable_store};
use crate::platform::safe_io;
use crate::platform::store_write::Written;
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::platform::store_write::CURATION_LOG;
const LISTED: usize = 10;
/// `_CONFIDENCE_ORDER`.
const CONFIDENCE: [&str; 3] = ["low", "medium", "high"];

/// What the call asks.
pub struct Request<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub keep: &'a str,
    pub others: &'a [&'a str],
    pub body_file: &'a str,
    /// Reads standard input as Python does, for `body_file` `-`; `None` when the caller cannot vouch for the text.
    pub stdin: &'a dyn Fn() -> Option<String>,
    pub drop: bool,
    pub approved: bool,
    pub today: &'a str,
    /// The id of the group the log entries share (`uuid.uuid4().hex`); `None` when it cannot be made.
    pub new_group: &'a dyn Fn() -> Option<String>,
}

/// Everything the writes need, decided.
struct Plan {
    root: PathBuf,
    keep_rel: String,
    notes: usize,
    links: usize,
    edits: Vec<(PathBuf, String)>,
    /// The problems of the store before the unify.
    before: Vec<Problem>,
    /// `originals`: the edited files as they were.
    originals: Held,
    /// `listings`: the index READMEs as they were.
    listings: Held,
    group: String,
}

/// `_resolve_notes`: the notes the arguments name, each a path and its path below the root.
fn resolved(root: &Path, args: &[&str]) -> Result<Vec<(PathBuf, String)>, Outcome> {
    let typed = note_files(root);
    let mut found = Vec::new();
    for arg in args {
        match resolve_note(root, arg, true) {
            Resolved::Many(rels) => {
                let listed: Vec<&str> = rels.iter().take(LISTED).map(String::as_str).collect();
                return Err(refused(&format!(
                    "ambiguous: {arg} matches {} notes: {}",
                    rels.len(),
                    listed.join(", ")
                )));
            }
            Resolved::One(path, rel) if typed.iter().any(|(_, _, other)| *other == rel) => {
                if safe_io::refuse_symlink_chain(root, &path).is_err() {
                    return cannot(format!(
                        "{rel} is a link or in a linked folder, unify the file itself"
                    ));
                }
                found.push((path, rel));
            }
            _ => return Err(refused(&format!("no note {arg}"))),
        }
    }
    Ok(found)
}

/// `_unify_readable_notes`: the parsed notes, refusing the same note twice, an unreadable one and mixed types.
fn readable(root: &Path, named: &[(PathBuf, String)]) -> Result<Vec<Note>, Outcome> {
    let distinct: BTreeSet<&String> = named.iter().map(|(_, rel)| rel).collect();
    if distinct.len() != named.len() {
        return Err(refused(
            "the same note is named twice: unify needs different notes",
        ));
    }
    let kinds = note_files(root);
    let mut notes = Vec::new();
    for (path, rel) in named {
        let Some((kind, _, _)) = kinds.iter().find(|(_, _, other)| other == rel) else {
            return Err(refused(&format!("no note {rel}")));
        };
        let note = read_note(kind, path, rel.clone());
        if note.error.is_some() || !matches!(note.meta, Value::Map(_)) {
            return cannot(format!(
                "{rel} has no readable frontmatter, fix it first (mem check)"
            ));
        }
        notes.push(note);
    }
    if notes.iter().any(|note| note.kind != notes[0].kind) {
        return Err(refused(
            "the notes are of different types: unify joins notes of one type",
        ));
    }
    Ok(notes)
}

/// The text of a `superseded_by` value; any other kind of value is refused.
fn superseded_by(note: &Note) -> Result<Option<&str>, Outcome> {
    match get(&note.meta, "superseded_by") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Str(name)) => Ok(Some(name)),
        Some(_) => cannot(format!(
            "{}: superseded_by is not a note name, fix it first",
            note.rel
        )),
    }
}

/// `_unify_refuse_superseded`: a note already superseded, and any note in the store that a note to unify supersedes.
fn refuse_superseded(root: &Path, notes: &[Note]) -> Result<(), Outcome> {
    for note in notes {
        if let Some(by) = superseded_by(note)? {
            return Err(refused(&format!(
                "{} is already superseded by {by}",
                note.rel
            )));
        }
    }
    let handles: BTreeSet<&str> = notes.iter().map(|note| handle(&note.rel)).collect();
    for note in discover_notes(root) {
        if !matches!(note.meta, Value::Map(_)) {
            continue;
        }
        if let Some(Value::Str(by)) = get(&note.meta, "superseded_by")
            && handles.contains(by.as_str())
        {
            return Err(refused(&format!(
                "{} is already superseded by {by}: unify into the note that replaced it, or leave it",
                note.rel
            )));
        }
    }
    Ok(())
}

/// Every link of a note; a note with a link this program cannot compare is refused.
fn targets(root: &Path, note: &Note) -> Result<BTreeSet<String>, Outcome> {
    exact_link_targets(root, note).map_or_else(
        || {
            cannot(format!(
                "{} has a link that leaves the store, which unify cannot compare: check the unified text \
                 keeps it, then use --drop",
                note.rel
            ))
        },
        Ok,
    )
}

/// `_unify_refuse_lost_links`: a unified text that drops links of the notes, unless the owner passed `--drop`.
fn refuse_lost_links(root: &Path, notes: &[Note], body: &str, drop: bool) -> Result<(), Outcome> {
    if drop {
        return Ok(());
    }
    let mut had = BTreeSet::new();
    for note in notes {
        had.extend(targets(root, note)?);
    }
    let unified = Note {
        body: body.to_owned(),
        ..notes[0].clone()
    };
    let kept = targets(root, &unified)?;
    let lost: Vec<String> = had
        .into_iter()
        .filter(|rel| !kept.contains(rel) && !notes.iter().any(|note| note.rel == *rel))
        .collect();
    if lost.is_empty() {
        return Ok(());
    }
    Err(refused(&format!(
        "the unified text drops the links {}; use --drop if that is meant.",
        lost.join(", ")
    )))
}

/// The topics of a note; any other shape than a list of texts (or none) is refused.
fn topics_of(note: &Note) -> Result<Vec<String>, Outcome> {
    let unreadable = || format!("{}: topics is not a list of names, fix it first", note.rel);
    match get(&note.meta, "topics") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::List(items)) => items
            .iter()
            .map(|item| match item {
                Value::Str(name) => Ok(name.clone()),
                _ => cannot(unreadable()),
            })
            .collect(),
        Some(_) => cannot(unreadable()),
    }
}

fn set(text: &str, rel: &str, key: &str, value: &Value) -> Result<String, Outcome> {
    set_field(text, key, Some(value)).or_else(|_| {
        cannot(format!(
            "{rel}: the field {key} cannot be rewritten, fix it first"
        ))
    })
}

/// `_unify_keep_text`: the text of the kept note: the new body, the union of the topics, the lowest confidence.
fn keep_text(notes: &[Note], body: &str, today: &str) -> Result<String, Outcome> {
    let keep = &notes[0];
    let text = &keep.text;
    let Some(parts) = frontmatter::split(text) else {
        return Err(refused(&format!("{} has no frontmatter", keep.rel)));
    };
    let mut union = topics_of(keep)?;
    for other in &notes[1..] {
        for topic in topics_of(other)? {
            if !union.contains(&topic) {
                union.push(topic);
            }
        }
    }
    let joined = format!("{}{body}", &text[..parts.end()]);
    let union = Value::List(union.into_iter().map(Value::Str).collect());
    let mut new_text = set(&joined, &keep.rel, "topics", &union)?;
    if keep.kind == "knowledge" {
        let lowest = notes
            .iter()
            .filter_map(|note| match get(&note.meta, "confidence") {
                Some(Value::Str(level)) => CONFIDENCE.iter().position(|known| known == level),
                _ => None,
            })
            .min();
        if let Some(rank) = lowest {
            new_text = set(
                &new_text,
                &keep.rel,
                "confidence",
                &Value::Str(CONFIDENCE[rank].to_owned()),
            )?;
        }
        new_text = set(
            &new_text,
            &keep.rel,
            "updated",
            &Value::Str(today.to_owned()),
        )?;
    }
    Ok(new_text)
}

/// `_unify_rewrite_links`: every link to an other note points at the kept note, the files added to `edits`; the
/// count.
fn rewrite_links(
    root: &Path,
    edits: &mut Vec<(PathBuf, String)>,
    others: &[(&Path, &str)],
    keep: &Path,
) -> Result<usize, Outcome> {
    let Ok(markdown) = markdown_files(root) else {
        return cannot("the notes of the store cannot be listed, check their permissions");
    };
    let mut links = 0;
    for path in markdown {
        let link = files::is_link(&path);
        let rel = below(root, &path)?;
        if others.iter().any(|(other, _)| *other == path) || is_index_readme(&rel) {
            continue;
        }
        let original = match edits.iter().find(|(edited, _)| *edited == path) {
            Some((_, text)) => text.clone(),
            None => match read_text(&path) {
                Ok(text) => text,
                // a link with nothing readable behind it has nothing to rewrite
                Err(_) if link => continue,
                Err(why) => {
                    return Err(refused(&format!(
                        "cannot read {rel} to rewrite its links ({why}): fix it, then unify"
                    )));
                }
            },
        };
        let mut text = original.clone();
        for (other, _) in others {
            let (edited, count) = link_edits_to(&text, &path, other, keep, cfg!(windows))
                .or_else(|why| unjudged(&rel, why))?;
            (text, links) = (edited, links + count);
        }
        if text != original {
            if link {
                return cannot(format!(
                    "{rel} is a link and names a note to unify, replace it with the file first"
                ));
            }
            put_edit(edits, path, text);
        }
    }
    Ok(links)
}

/// A key put again keeps its place, as in a dict.
fn put_edit(edits: &mut Vec<(PathBuf, String)>, path: PathBuf, text: String) {
    match edits.iter_mut().find(|(edited, _)| *edited == path) {
        Some(slot) => slot.1 = text,
        None => edits.push((path, text)),
    }
}

/// The problems `after` holds beyond `before`: counted by file and message, so a second copy is new.
fn new_problems(before: &[Problem], after: Vec<Problem>) -> Vec<Problem> {
    let count = |problems: &[Problem]| {
        let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
        for p in problems {
            *counts
                .entry((p.path.clone(), p.message.clone()))
                .or_default() += 1;
        }
        counts
    };
    let (was, now) = (count(before), count(&after));
    after
        .into_iter()
        .filter(|p| {
            let key = (p.path.clone(), p.message.clone());
            now[&key] > was.get(&key).copied().unwrap_or(0)
        })
        .collect()
}

/// The decisions: the plan the writes follow, or a refusal.
fn decide(call: &Request, store: &Path, body: &str) -> Result<Plan, Outcome> {
    let Ok(root) = files::real_path(store) else {
        return cannot(UNRESOLVED);
    };
    if stat_raises(&root) {
        return cannot(format!("{} cannot be checked", root.display()));
    }
    if let Some(problem) = unlisted_folder(&root) {
        return Err(refused(&problem));
    }
    let args: Vec<&str> = std::iter::once(call.keep)
        .chain(call.others.iter().copied())
        .collect();
    let named = resolved(&root, &args)?;
    let notes = readable(&root, &named)?;
    refuse_superseded(&root, &notes)?;
    refuse_lost_links(&root, &notes, body, call.drop)?;

    let keep_handle = handle(&notes[0].rel).to_owned();
    let mut edits = vec![(named[0].0.clone(), keep_text(&notes, body, call.today)?)];
    for (other, (path, _)) in notes.iter().zip(&named).skip(1) {
        let text = set(
            &other.text,
            &other.rel,
            "superseded_by",
            &Value::Str(keep_handle.clone()),
        )?;
        edits.push((path.clone(), text));
    }
    let others: Vec<(&Path, &str)> = named[1..]
        .iter()
        .map(|(path, rel)| (path.as_path(), rel.as_str()))
        .collect();
    let links = rewrite_links(&root, &mut edits, &others, &named[0].0)?;
    let paths: Vec<&Path> = edits.iter().map(|(path, _)| path.as_path()).collect();
    if let Some(problem) = locked_refusal(&root, &paths)? {
        return Err(refused(&problem));
    }
    let before = check(&root).or_else(|stop| {
        cannot(match stop {
            Stop::Message(why) => why,
            Stop::Unsupported => "the store cannot be checked, run mem check".to_owned(),
        })
    })?;
    let mut originals = Held::new();
    for (path, _) in &edits {
        put(&mut originals, path.clone(), read_held(path)?);
    }
    let listings = listings_of(&root)?;
    if !log_is_usable(&root.join(CURATION_LOG)) {
        return cannot(UNUSABLE_LOG);
    }
    let Some(group) = (call.new_group)() else {
        return cannot(NO_GROUP);
    };
    Ok(Plan {
        root,
        keep_rel: notes[0].rel.clone(),
        notes: notes.len(),
        links,
        edits,
        before,
        originals,
        listings,
        group,
    })
}

/// `_unify_undo_on_problems`: every file put back, and the problems raised.
fn undone(written: &Written, problems: &[Problem]) -> Outcome {
    let listed: Vec<String> = problems.iter().map(ToString::to_string).collect();
    let (count, listed) = (problems.len(), listed.join("\n"));
    refused(&match written.put_back() {
        Ok(()) => {
            format!("the unified notes have {count} problems, so nothing was written:\n{listed}")
        }
        Err(left) => {
            format!(
                "the unified notes have {count} problems:\n{listed}\ncould not put back: {left}"
            )
        }
    })
}

/// `_unify_new_problems`: the `check` problems the edits introduced; an index that cannot be updated is one.
/// `Err` is why the store cannot be judged or the index cannot be written.
fn introduced(plan: &Plan, written: &mut Written) -> Result<Vec<Problem>, String> {
    let unjudged = "the unified notes cannot be checked";
    match render_pending(&plan.root) {
        Err(Stop::Message(message)) => Ok(vec![Problem {
            path: plan.keep_rel.clone(),
            line: 1,
            message: format!("the index was not updated ({message})"),
        }]),
        Err(Stop::Unsupported) => Err(unjudged.to_owned()),
        Ok(rendered) => {
            keep_listings(written, &plan.listings, &rendered);
            rendered.write()?;
            check(&plan.root)
                .map(|after| new_problems(&plan.before, after))
                .map_err(|_| unjudged.to_owned())
        }
    }
}

/// The side effects in Python's order, each recorded in `written` as it is done. `Ok` holds the problems the edits
/// introduced; the log is written only when there are none.
fn write_all(plan: &Plan, written: &mut Written) -> Result<Vec<Problem>, String> {
    let at = |path: &Path, error: &std::io::Error| files::io_error(path, error).message;
    let log = plan.root.join(CURATION_LOG);
    for (path, text) in &plan.edits {
        let Some((_, before)) = plan.originals.iter().find(|(key, _)| key == path) else {
            return Err(no_original(path));
        };
        safe_io::replace_file(path, text.as_bytes(), None).map_err(|e| at(path, &e))?;
        written.file(path, Some(before.clone()));
    }
    let problems = introduced(plan, written)?;
    if !problems.is_empty() {
        return Ok(problems);
    }
    let held = (&plan.listings, &plan.originals);
    let entries = log_entries(&plan.root, held, &plan.group, "unify", None)
        .map_err(|outcome| reason(&outcome))?;
    written.append(&log, &entries).map_err(|e| at(&log, &e))?;
    Ok(problems)
}

/// Writes, puts everything back when a write fails or a problem appears, and says what the command did.
fn write_and_report(call: &Request, plan: &Plan) -> Outcome {
    let mut written = Written::default();
    match write_all(plan, &mut written) {
        Ok(problems) if problems.is_empty() => {}
        Ok(problems) => return undone(&written, &problems),
        Err(why) => return refused(&written.report(&why, "; nothing was written")),
    }
    let int = |n: usize| Json::Int(i64::try_from(n).unwrap_or(i64::MAX));
    usage::log_usage(
        Some(&plan.root),
        &[
            ("cmd", Json::Str("unify".to_owned())),
            ("notes", int(plan.notes)),
            ("links", int(plan.links)),
            ("drop", Json::Bool(call.drop)),
        ],
        call.env,
        &usage::utc_stamp(call.env),
        call.cwd,
    );
    done(
        format!(
            "{}\tunified from {} notes, {} links rewritten\n",
            handle(&plan.keep_rel),
            plan.notes,
            plan.links
        ),
        String::new(),
        0,
    )
}

/// Runs `mem unify`: every refusal comes before the first write.
#[must_use]
pub fn unify_notes(call: &Request) -> Outcome {
    let store = match writable_store(call.store) {
        Ok(store) => store,
        Err(outcome) => return outcome,
    };
    let body = match body_text(call.body_file, call.stdin) {
        Ok(text) => text,
        Err(Unread::Refused(message)) => return refused(&message),
        Err(Unread::Unjudged) => {
            return refused("standard input cannot be read as UTF-8 text");
        }
    };
    let texts = [body.as_str()];
    let screened = match screen_refusing(call.env, (&texts, &texts), "note", true, call.approved) {
        Ok(screened) => screened,
        Err(outcome) => return outcome,
    };
    let decision = decide(call, store, &body);
    // Python makes the forbidden-terms list in its scan, before it looks at the notes.
    if let Err(outcome) = screened.make_list() {
        return outcome;
    }
    match decision {
        Ok(plan) => write_and_report(call, &plan),
        Err(outcome) => outcome,
    }
}

#[cfg(test)]
mod tests;
