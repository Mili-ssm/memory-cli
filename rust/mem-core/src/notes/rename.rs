//! `mem rename NOTE NEW_STEM` (`commands/edit.py` `cmd_rename`, `rename_note`): a literature or knowledge note
//! renamed in its folder, with the links to it, its copy of the sources and the index.
//!
//! The decisions come first and any of them can hand the call to Python: the note, the new name, the new text of
//! every file that links to the note, the files the log will hold, the symlinks and files this port reads
//! differently. A refusal Python words before it writes is answered here, with exit code 1. The writes follow in
//! Python's order, one by one and never merged (the rewritten files, the note, its sources folder, the index, the
//! log); a write that fails puts back everything already changed (an index Python refuses after the rename is no
//! failed write: it is answered with its "renamed but" text). Python takes no write lock and logs no usage line for
//! this command.
//!
//! The pure parts are in `name.rs` (the naming rules) and `links.rs` (the text of a rewritten file).

pub(super) mod links;
mod name;

use self::links::{handle_fields, link_edits};
use self::name::{naming_problem, prefix_problem, windows_device};
use super::Stop;
use super::answer::reason;
use super::answer::refused;
use super::check::markdown_files;
use super::discover::{note_files, read_note, read_text, unlisted_folder};
use super::index::{
    Rendered, check_index_after, judged_listing_paths, listing_paths, render_pending,
};
use super::meta::get;
use super::resolve::{Resolved, handle, resolve_note};
use super::synthesis::{linked_log_refusal, log_is_usable};
use crate::files::{self, Win32Error};
use crate::memories::{Outcome, done, moved_group_line, writable_store};
use crate::platform::file_journal::sha256_hex;
use crate::platform::store_write::Written;
use crate::platform::{files as platform_files, safe_io};
use crate::py::repr::repr_str;
use crate::usage;
use std::path::{Path, PathBuf};

const SOURCES_DIR: &str = ".sources";
use crate::platform::store_write::CURATION_LOG;
const LISTED: usize = 10;
pub(super) const UNRESOLVED: &str = "the store path cannot be resolved";
pub(super) const UNUSABLE_LOG: &str = ".curation-log cannot be appended to, check the file";
pub(super) const NO_GROUP: &str = "the system gave no random id for the log";
pub(super) const UNLISTABLE: &str = "the index of the store cannot be rebuilt, run mem check";
/// `<folder>/<domain>/<file>.md`
const NOTE_PATH_PARTS: usize = 3;

/// Why a file cannot be rewritten.
#[derive(Debug, Clone, Copy)]
pub(super) struct Unjudged(pub(super) &'static str);

/// What the call asks.
pub struct Request<'a> {
    pub store: Option<&'a Path>,
    pub note: &'a str,
    pub new_stem: &'a str,
    /// The id of the group the log entries share (`uuid.uuid4().hex`); `None` when it cannot be made.
    pub new_group: &'a dyn Fn() -> Option<String>,
}

/// A file with the bytes it held before the call, as an ordered map holds it: a key put again keeps its place.
pub(super) type Held = Vec<(PathBuf, Vec<u8>)>;

pub(super) fn put(held: &mut Held, path: PathBuf, bytes: Vec<u8>) {
    match held.iter_mut().find(|(key, _)| *key == path) {
        Some(slot) => slot.1 = bytes,
        None => held.push((path, bytes)),
    }
}

/// Everything the writes need, decided.
struct Plan {
    root: PathBuf,
    old: PathBuf,
    new: PathBuf,
    /// The renamed note below the root, `/`-separated.
    new_rel: String,
    old_rel: String,
    /// The folder of the note's sources and where it moves to; `None` when there is none.
    sources: Option<(PathBuf, PathBuf)>,
    edits: Vec<(PathBuf, String)>,
    links: usize,
    /// `originals`: the files the log holds as they were, the renamed note under its new path.
    originals: Held,
    /// `listings`: the index READMEs as they were.
    listings: Held,
    /// Why the index of the renamed store is refused, as Python words it after the rename; `None` when it renders.
    index_refusal: Option<String>,
    group: String,
}

/// The refusal for a file or state the change cannot take: exit 2, nothing written.
pub(super) fn cannot<T>(why: impl std::fmt::Display) -> Result<T, Outcome> {
    Err(done(
        String::new(),
        format!("mem: {why}; nothing was written.\n"),
        2,
    ))
}

/// The refusal for a file whose links or fields this program cannot rewrite.
pub(super) fn unjudged<T>(rel: &str, Unjudged(why): Unjudged) -> Result<T, Outcome> {
    cannot(format!("{rel}: {why}"))
}

/// `path.relative_to(root).as_posix()` of a path below the root.
pub(super) fn below(root: &Path, path: &Path) -> Result<String, Outcome> {
    let parts: Option<Vec<&str>> = path
        .strip_prefix(root)
        .ok()
        .and_then(|rel| rel.components().map(|c| c.as_os_str().to_str()).collect());
    parts.map(|parts| parts.join("/")).map_or_else(
        || {
            cannot(format!(
                "{}: the file name is not UTF-8 text, rename it first",
                path.display()
            ))
        },
        Ok,
    )
}

/// `_rename_source`: the literature or knowledge note `arg` names exactly, its path and its path below the root.
fn source(root: &Path, arg: &str) -> Result<(PathBuf, String), Outcome> {
    let not_renamed = || {
        refused(&format!(
            "{arg} is not a literature or knowledge note: give its path or exact handle \
             (no prefix; investigations are not renamed)"
        ))
    };
    let (path, rel) = match resolve_note(root, arg, false) {
        Resolved::Many(found) => {
            let listed: Vec<&str> = found.iter().take(LISTED).map(String::as_str).collect();
            return Err(refused(&format!(
                "ambiguous: {arg} matches {} notes: {}",
                found.len(),
                listed.join(", ")
            )));
        }
        Resolved::None => return Err(not_renamed()),
        Resolved::One(path, rel) => (path, rel),
    };
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() != NOTE_PATH_PARTS
        || !matches!(parts[0], "literature" | "knowledge")
        || parts[2] == "README.md"
        || parts.iter().any(|part| part.starts_with('.'))
    {
        return Err(not_renamed());
    }
    Ok((path, rel))
}

/// A path that exists as a link and not as the file or folder it points at: Python replaces or follows it in
/// its own way.
fn dangles(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok() && !path.exists()
}

/// `_rename_check_name`, then the taken name: why `stem` is no name for the note, if it is not.
fn name_refusal(root: &Path, old: &Path, rel: &str, stem: &str) -> Result<Option<String>, Outcome> {
    let kind = rel.split('/').next().unwrap_or_default();
    if let Some(problem) = naming_problem(kind, stem) {
        return Ok(Some(problem));
    }
    if kind == "literature" {
        let note = read_note("literature", old, rel.to_owned());
        let old_stem = handle(rel);
        let prefix = prefix_problem(old_stem, stem, get(&note.meta, "authors"));
        if prefix.is_some() {
            return Ok(prefix);
        }
    }
    let new = old.with_file_name(format!("{stem}.md"));
    if files::stat_raises(&new) {
        return cannot(format!("{} cannot be checked", new.display()));
    }
    if dangles(&new) {
        return cannot(format!(
            "{} is a link that points nowhere, remove it first",
            new.display()
        ));
    }
    let taken = new.exists()
        || note_files(root)
            .iter()
            .any(|(_, _, other)| handle(other) == stem);
    Ok(taken.then(|| format!("a note named '{stem}' already exists")))
}

/// `_rename_link_edits`: the new text of every markdown file that links to, or names the handle or copy of, the
/// note, and the count of the places changed.
fn link_plan(
    root: &Path,
    (old, old_stem): (&Path, &str),
    stem: &str,
) -> Result<(Vec<(PathBuf, String)>, usize), Outcome> {
    let Ok(markdown) = markdown_files(root) else {
        return cannot("the notes of the store cannot be listed, check their permissions");
    };
    let copy = format!("{SOURCES_DIR}/{old_stem}/");
    let new_copy = format!("{SOURCES_DIR}/{stem}/");
    let new_name = format!("{stem}.md");
    let (mut edits, mut links) = (Vec::new(), 0);
    for path in markdown {
        let link = files::is_link(&path);
        let rel = below(root, &path)?;
        let text = match read_text(&path) {
            Ok(text) => text,
            // a link with nothing readable behind it has nothing to rewrite
            Err(_) if link => continue,
            Err(why) => {
                return Err(refused(&format!(
                    "cannot read {rel} to rewrite its links ({why}): fix it, then rename"
                )));
            }
        };
        let (edited, mut count) = link_edits(&text, &path, old, &new_name, cfg!(windows))
            .or_else(|why| unjudged(&rel, why))?;
        count += edited.matches(&copy).count();
        let (edited, named) =
            handle_fields(&edited, old_stem, stem).or_else(|why| unjudged(&rel, why))?;
        count += named;
        if count > 0 {
            if link {
                return cannot(format!(
                    "{rel} is a link and names the note, replace it with the file first"
                ));
            }
            edits.push((path, edited.replace(&copy, &new_copy)));
            links += count;
        }
    }
    Ok((edits, links))
}

/// `_rename_refuse_locked`: the files and folders the call must write and cannot.
pub(super) fn locked_refusal(root: &Path, paths: &[&Path]) -> Result<Option<String>, Outcome> {
    let mut locked = Vec::new();
    for path in paths.iter().filter(|path| !platform_files::can_write(path)) {
        locked.push(below(root, path)?);
    }
    Ok((!locked.is_empty()).then(|| format!("not writable: {}", locked.join(", "))))
}

pub(super) fn read_held(path: &Path) -> Result<Vec<u8>, Outcome> {
    let bytes =
        std::fs::read(path).or_else(|error| cannot(files::io_error(path, &error).message))?;
    if std::str::from_utf8(&bytes).is_err() {
        return cannot(format!(
            "{} is not UTF-8 text, fix it first",
            path.display()
        ));
    }
    Ok(bytes)
}

/// The sources folder of the note and where it moves to, when it has one; a refusal when the new place is
/// taken or a link is in the way.
fn sources_of(
    root: &Path,
    (old_stem, stem): (&str, &str),
) -> Result<Option<(PathBuf, PathBuf)>, Outcome> {
    let folder = root.join(SOURCES_DIR);
    let (sources, moved) = (folder.join(old_stem), folder.join(stem));
    if [&moved, &sources]
        .into_iter()
        .any(|path| files::stat_raises(path))
    {
        return cannot(format!("the sources in {SOURCES_DIR} cannot be checked"));
    }
    if dangles(&moved) {
        return cannot(format!(
            "{SOURCES_DIR}/{stem} is a link that points nowhere, remove it first"
        ));
    }
    if moved.exists() {
        return Err(refused(&format!("{SOURCES_DIR}/{stem} already exists")));
    }
    if std::fs::symlink_metadata(&sources).is_err() {
        return Ok(None);
    }
    if safe_io::refuse_symlink_chain(root, &sources).is_err() {
        return cannot(format!(
            "{SOURCES_DIR}/{old_stem} is a link and cannot be moved, replace it with the folder first"
        ));
    }
    Ok(sources.is_dir().then_some((sources, moved)))
}

/// The decisions: the plan the writes follow, or the answer.
fn decide(call: &Request) -> Result<Plan, Outcome> {
    let root = writable_store(call.store)?;
    let Ok(root) = files::real_path(root) else {
        return cannot(UNRESOLVED);
    };
    if let Some(problem) = unlisted_folder(&root) {
        return Err(refused(&problem));
    }
    let (old, old_rel) = source(&root, call.note)?;
    if safe_io::refuse_symlink_chain(&root, &old).is_err() {
        return cannot(format!(
            "{old_rel} is a link or in a linked folder, rename the file itself"
        ));
    }
    let stem = call.new_stem.strip_suffix(".md").unwrap_or(call.new_stem);
    // `Path.with_name` raises `ValueError` for a name with a folder in it: Python's traceback
    if stem.contains('/') || (cfg!(windows) && stem.contains(['\\', ':'])) {
        return cannot(format!("the new name {stem} cannot contain a folder"));
    }
    if cfg!(windows) && windows_device(stem) {
        return cannot(format!(
            "{stem} is a device name on Windows, choose another"
        ));
    }
    let old_stem = handle(&old_rel).to_owned();
    if let Some(problem) = name_refusal(&root, &old, &old_rel, stem)? {
        return Err(refused(&problem));
    }
    let sources = sources_of(&root, (&old_stem, stem))?;
    let (edits, links) = link_plan(&root, (&old, &old_stem), stem)?;
    let mut writable: Vec<&Path> = edits.iter().map(|(path, _)| path.as_path()).collect();
    writable.extend([old.as_path(), old.parent().unwrap_or(&root)]);
    if let Some((folder, _)) = &sources {
        writable.extend([folder.as_path(), folder.parent().unwrap_or(&root)]);
    }
    if let Some(problem) = locked_refusal(&root, &writable)? {
        return Err(refused(&problem));
    }
    let new = old.with_file_name(format!("{stem}.md"));
    let new_rel = below(&root, &new)?;
    let mut originals = Held::new();
    for path in edits.iter().map(|(path, _)| path).chain([&old]) {
        let key = if *path == old {
            new.clone()
        } else {
            path.clone()
        };
        put(&mut originals, key, read_held(path)?);
    }
    let listings = held_listings(&root)?;
    let index_refusal = index_after(&root, (&old_rel, &new_rel), &edits, &originals, &new)?;
    if let Some(refusal) = linked_log_refusal(&root.join(CURATION_LOG), 1) {
        return Err(refusal);
    }
    if !log_is_usable(&root.join(CURATION_LOG)) {
        return cannot(UNUSABLE_LOG);
    }
    let Some(group) = (call.new_group)() else {
        return cannot(NO_GROUP);
    };
    Ok(Plan {
        root,
        old,
        new,
        new_rel,
        old_rel,
        sources,
        edits,
        links,
        originals,
        listings,
        index_refusal,
        group,
    })
}

/// The verdict on the index of the store as the rename leaves it, before the first write: the refusal Python words
/// after the rename, or `None`. The files it hides (`.sources`) are no part of the index.
fn index_after(
    root: &Path,
    (old_rel, new_rel): (&str, &str),
    edits: &[(PathBuf, String)],
    originals: &Held,
    new: &Path,
) -> Result<Option<String>, Outcome> {
    // The note moves with the text its own edit gives it, or the text it has now.
    let mut moved = originals
        .iter()
        .find(|(path, _)| path == new)
        .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned());
    let mut overlay = Vec::new();
    for (path, text) in edits {
        let rel = below(root, path)?;
        if rel == old_rel {
            moved = Some(text.clone());
        } else {
            overlay.push((rel, Some(text.clone())));
        }
    }
    overlay.push((new_rel.to_owned(), moved));
    overlay.push((old_rel.to_owned(), None));
    match check_index_after(root, &overlay) {
        Ok(()) => Ok(None),
        Err(Stop::Message(why)) => Ok(Some(why)),
        Err(Stop::Unsupported) => cannot(UNLISTABLE),
    }
}

/// The README listings of the store as they are now.
pub(super) fn listings_of(root: &Path) -> Result<Held, Outcome> {
    // A refusal with a message is answered by the write path, which lists no README here.
    let Ok(paths) = judged_listing_paths(root) else {
        return cannot(UNLISTABLE);
    };
    read_listings(paths)
}

/// The README listings of the store as they are now, with no verdict on the index.
fn held_listings(root: &Path) -> Result<Held, Outcome> {
    // `_index_files` lists none when the topics or the targets are refused: the same refusal ends the rename after.
    let paths = match listing_paths(root) {
        Ok(paths) => paths,
        Err(Stop::Message(_)) => Vec::new(),
        Err(Stop::Unsupported) => return cannot(UNLISTABLE),
    };
    read_listings(paths)
}

fn read_listings(paths: Vec<PathBuf>) -> Result<Held, Outcome> {
    let mut held = Held::new();
    for path in paths.into_iter().filter(|path| files::is_file(path)) {
        let bytes = read_held(&path)?;
        put(&mut held, path, bytes);
    }
    Ok(held)
}

/// Records in `written` the index READMEs as they are, and as absent the ones `rendered` would create.
pub(super) fn keep_listings(written: &mut Written, listings: &Held, rendered: &Rendered) {
    for (path, bytes) in listings {
        written.file(path, Some(bytes.clone()));
    }
    for path in rendered.paths() {
        if !path.exists() {
            written.file(path, None);
        }
    }
}

/// Why a file with no held original is not written: putting back would remove it.
pub(super) fn no_original(path: &Path) -> String {
    format!("{}: its original text is not held", path.display())
}

pub(super) fn failed_at(path: &Path, error: &std::io::Error) -> Outcome {
    refused(&files::io_error(path, error).message)
}

/// `Path.rename`: the text of its `OSError` names both paths.
pub(super) fn rename_message(from: &Path, to: &Path, error: std::io::Error) -> String {
    let error = if cfg!(windows) {
        Win32Error::wrap(error)
    } else {
        error
    };
    let mut message = files::io_error(from, &error).message;
    message.push_str(" -> ");
    repr_str(&mut message, &to.to_string_lossy());
    message
}

/// `_with_changed_listings` and `_log_group`: one entry per changed file, sharing the group, as the files are now.
/// `moved` is the file that was renamed and the path it had before.
pub(super) fn log_entries(
    root: &Path,
    (listings, originals): (&Held, &Held),
    group: &str,
    action: &str,
    moved: Option<(&Path, &str)>,
) -> Result<String, Outcome> {
    let mut changed = Held::new();
    for (path, before) in listings {
        let now_bytes = std::fs::read(path).map_err(|e| failed_at(path, &e))?;
        if now_bytes != *before {
            put(&mut changed, path.clone(), before.clone());
        }
    }
    for (path, before) in originals {
        put(&mut changed, path.clone(), before.clone());
    }
    // `_group_entries` stamps with the real clock, which no test pin changes.
    let now = usage::utc_now();
    let mut entries = String::new();
    for (path, before) in &changed {
        let after = std::fs::read(path).map_err(|e| failed_at(path, &e))?;
        let handle = below(root, path)?;
        let before = String::from_utf8_lossy(before);
        let digest = sha256_hex(&after);
        let at = (handle.as_str(), group);
        entries.push_str(&match moved {
            Some((new, from)) if path == new => {
                moved_group_line(&now, action, at, (&before, &digest), from)
            }
            _ => crate::memories::group_line(&now, action, at, (&before, &digest)),
        });
    }
    Ok(entries)
}

/// Why the writes stopped: a failure to put back, or the answer Python gives after a rename that stands.
enum Halt {
    Failed(String),
    Unindexed(String),
}

/// The side effects in Python's order, each recorded in `written` as it is done.
fn write_all(plan: &Plan, written: &mut Written) -> Result<(), Halt> {
    let at =
        |path: &Path, error: &std::io::Error| Halt::Failed(files::io_error(path, error).message);
    let log = plan.root.join(CURATION_LOG);
    for (path, text) in &plan.edits {
        // the held text of the renamed note sits under its new name
        let held = if *path == plan.old { &plan.new } else { path };
        let Some((_, before)) = plan.originals.iter().find(|(key, _)| key == held) else {
            return Err(Halt::Failed(no_original(path)));
        };
        safe_io::replace_file(path, text.as_bytes(), None).map_err(|e| at(path, &e))?;
        written.file(path, Some(before.clone()));
    }
    let sources = plan.sources.iter().filter(|(from, _)| from.is_dir());
    for (from, to) in std::iter::once(&(plan.old.clone(), plan.new.clone())).chain(sources) {
        std::fs::rename(from, to).map_err(|e| Halt::Failed(rename_message(from, to, e)))?;
        written.moved(from, to);
    }
    if let Some(why) = &plan.index_refusal {
        return Err(Halt::Unindexed(why.clone()));
    }
    let unindexed = |why: &str| Halt::Failed(format!("the index was not updated ({why})"));
    match render_pending(&plan.root) {
        Ok(rendered) => {
            keep_listings(written, &plan.listings, &rendered);
            rendered.write().map_err(Halt::Failed)?;
        }
        Err(Stop::Message(why)) => return Err(unindexed(&why)),
        // The decision judged this index before the first write: only a store changed since can get here.
        Err(Stop::Unsupported) => return Err(unindexed("the store changed during the rename")),
    }
    let moved = Some((plan.new.as_path(), plan.old_rel.as_str()));
    let held = (&plan.listings, &plan.originals);
    let entries = log_entries(&plan.root, held, &plan.group, "rename", moved)
        .map_err(|outcome| Halt::Failed(reason(&outcome)))?;
    written.append(&log, &entries).map_err(|e| at(&log, &e))
}

/// Writes, puts everything back when a write fails, and says what the command did.
fn write_and_report(plan: &Plan) -> Outcome {
    let mut written = Written::default();
    match write_all(plan, &mut written) {
        Ok(()) => {}
        Err(Halt::Failed(why)) => return refused(&written.report(&why, "; nothing was written")),
        Err(Halt::Unindexed(why)) => {
            return refused(&format!(
                "{} was renamed but the index was not updated ({why}): fix it, then run mem index",
                plan.new_rel
            ));
        }
    }
    let plural = |n: usize, noun: &str| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
    done(
        format!("{}\n", plan.new_rel),
        format!(
            "rewrote {} in {}\n",
            plural(plan.links, "link"),
            plural(plan.edits.len(), "file")
        ),
        0,
    )
}

/// Runs `mem rename`: every refusal comes before the first write.
#[must_use]
pub fn rename_note(call: &Request) -> Outcome {
    match decide(call) {
        Ok(plan) => write_and_report(&plan),
        Err(outcome) => outcome,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{Held, index_after, put, rename_message};
    use crate::memories::Outcome;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_key_put_again_keeps_its_place_and_takes_the_new_bytes() {
        let mut held = Held::new();
        put(&mut held, PathBuf::from("a"), b"1".to_vec());
        put(&mut held, PathBuf::from("b"), b"2".to_vec());
        put(&mut held, PathBuf::from("a"), b"3".to_vec());
        assert_eq!(
            held,
            vec![
                (PathBuf::from("a"), b"3".to_vec()),
                (PathBuf::from("b"), b"2".to_vec())
            ]
        );
    }

    #[test]
    fn a_failed_rename_names_both_paths_as_python_does() {
        let error = std::io::Error::from_raw_os_error(13);
        assert_eq!(
            rename_message(Path::new("/s/a.md"), Path::new("/s/b.md"), error),
            "[Errno 13] Permission denied: '/s/a.md' -> '/s/b.md'"
        );
    }

    /// The index is judged on the store as the rename leaves it: a new name Python reads as lone surrogates
    /// cannot be indexed, and the call goes to Python before any write.
    #[test]
    fn a_new_name_the_index_cannot_judge_is_refused_before_the_writes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("topics.yaml"), "a: {}\n").unwrap();
        let (old_rel, text) = ("knowledge/a/old.md", "---\nclaim: x\n---\n\nbody\n");
        let mut held = Held::new();
        for (rel, stem) in [
            ("knowledge/a/new.md", "new"),
            ("knowledge/a/n\u{10ff80}.md", "n"),
        ] {
            let new = dir.path().join(rel);
            put(&mut held, new.clone(), text.as_bytes().to_vec());
            let verdict = index_after(dir.path(), (old_rel, rel), &[], &held, &new);
            let stood_in = stem == "n";
            assert!(
                matches!(&verdict, Err(Outcome::Done { code: 2, .. })) == stood_in,
                "{rel}: {}",
                verdict.is_ok()
            );
        }
    }
}

#[cfg(test)]
mod failure_tests;
