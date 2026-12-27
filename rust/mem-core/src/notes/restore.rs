//! `mem restore` of a record of the store that is no memory: a synthesis (`s:<handle>`) or a note
//! (`commands/memory/moves.py` `cmd_restore`, `_restore_synthesis`, `_restore_store_note`, `_restore_note`): put
//! back the text the record had before its newest logged change that no restore has used yet, and log that it was
//! used.
//!
//! The newest change may be a group action (a rename, unify or distinct of several files: entries sharing a
//! `group`): then every file of the group is put back, or none (`_restore_group`). A log this port does not read as
//! Python does goes to Python. An index Python refuses after the undo is answered with its message; one only
//! Python can word (a year beyond 128 bits, a name that is not UTF-8, topics it words itself) goes to Python.
//! Every decision, the refusals included, is made before the first write; the write lock is taken as in Python,
//! around the decision and the writes.

use super::Stop;
use super::discover::unlisted_folder;
use super::index::{apply_index, check_index_after};
use super::rename::rename_message;
use super::resolve::{Resolved, handle as note_handle, resolve_note};
use super::stats::is_index_readme;
use super::synthesis::is_handle;
use crate::config::{self, Env};
use crate::files;
use crate::memories::{
    GroupMember, Logged, Outcome, done, group_members, last_logged, log_undone, put_back_in,
    replace_text, run_locked,
};
use crate::platform::file_journal::sha256_hex;
use crate::platform::files as platform_files;
use crate::usage::{self, Json};
use std::path::{Component, Path, PathBuf};

const SYNTHESES_DIR: &str = "syntheses";
use crate::platform::store_write::CURATION_LOG;
const SOURCES_DIR: &str = ".sources";

/// What the command needs: the store (a folder), the handle as typed.
pub struct Request<'a> {
    pub env: &'a Env,
    pub cwd: &'a Path,
    pub store: &'a Path,
    pub handle: &'a str,
    /// What [`named_record`] found for the handle, once, before the lock.
    pub named: Named,
}

/// The record a `restore` handle names when it is no memory.
pub enum Named {
    Synthesis,
    /// A note of the store: its file and its path under the store.
    Note(PathBuf, String),
}

/// The synthesis or the note of the store `restore` of this handle names; `None` for the restore of a memory.
#[must_use]
pub fn named_record(store: Option<&Path>, handle: &str) -> Option<Named> {
    if handle.starts_with("s:") {
        return Some(Named::Synthesis);
    }
    if handle.starts_with("m:") {
        return None;
    }
    match resolve_note(store?, handle, true) {
        Resolved::One(path, rel) => Some(Named::Note(path, rel)),
        _ => None,
    }
}

/// The record to restore, the log that holds its entries and the words the answer uses.
struct Plan {
    path: PathBuf,
    log_folder: PathBuf,
    log_handle: String,
    label: String,
    scope: &'static str,
    logged: Logged,
    stderr: String,
    /// Set when the newest change is a group action: the files to put back instead of `path`.
    group: Option<Group>,
}

/// The files of a group action to undo, and whether the indexes are rebuilt after them.
struct Group {
    members: Vec<GroupMember>,
    rebuild: bool,
}

fn refusal(stderr: &str, message: &str) -> Outcome {
    done(String::new(), format!("{stderr}mem: {message}\n"), 2)
}

/// `document.split_ref` then `_synthesis_ref_path`: the handle of the synthesis `reference` names, when its file
/// exists (a section of a synthesis names none).
fn synthesis_of(store: &Path, reference: &str) -> Option<(String, PathBuf)> {
    let name = reference.strip_prefix("s:").unwrap_or(reference);
    let (handle, section) = name.split_once('#').unwrap_or((name, ""));
    let path = store.join(SYNTHESES_DIR).join(format!("{handle}.md"));
    (section.is_empty() && is_handle(handle) && files::is_file(&path))
        .then(|| (handle.to_owned(), path))
}

/// `_synthesis_newest_group`: the store's log names a group action as the newest change to the synthesis, which
/// is so when the file is as that action left it (or the synthesis has no entry of its own).
fn newest_group(
    store: &Path,
    rel: &str,
    path: &Path,
    own: Option<&Logged>,
) -> Result<Option<Logged>, Outcome> {
    let Some(group) = last_logged(store, rel)?.filter(|entry| entry.grouped) else {
        return Ok(None);
    };
    if own.is_none() {
        return Ok(Some(group));
    }
    let Ok(bytes) = std::fs::read(path) else {
        return Err(refusal(
            "",
            &format!("cannot read {rel}, so nothing was restored"),
        ));
    };
    Ok((group.after.as_deref() == Some(&sha256_hex(&bytes))).then_some(group))
}

/// A file name of the log Python joins to the store: only plain components stay below it, spelled as the store's
/// own names are (`a/b.md`: no empty, `.` or backslashed part), so the overlay of the undo matches it by text.
fn below_store(rel: &str) -> bool {
    !rel.is_empty()
        && rel
            .split('/')
            .all(|part| !part.is_empty() && part != "." && !part.contains('\\'))
        && Path::new(rel)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// `Path(name).stem`.
fn stem(rel: &str) -> &str {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    match name.rfind('.') {
        Some(at) if at > 0 && at + 1 < name.len() => &name[..at],
        _ => name,
    }
}

/// `_restore_file_current`: the file of the logged change is still as that change left it.
fn current(store: &Path, member: &GroupMember) -> Result<bool, Outcome> {
    let path = store.join(&member.handle);
    if !files::is_file(&path) {
        return Ok(false);
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Err(refusal(
            "",
            &format!("cannot read {}, so nothing was restored", member.handle),
        ));
    };
    Ok(member.after.as_deref() == Some(&sha256_hex(&bytes)))
}

/// The files the undo of `members` leaves, in memory: each member's text back at its origin, a renamed note gone.
fn after_undo(members: &[GroupMember]) -> Vec<(String, Option<String>)> {
    let mut files: Vec<(String, Option<String>)> = Vec::new();
    let mut set = |rel: &str, text: Option<String>| {
        files.retain(|(r, _)| r != rel);
        files.push((rel.to_owned(), text));
    };
    for member in members {
        set(
            member.from.as_deref().unwrap_or(&member.handle),
            Some(member.before.clone()),
        );
        if member.from.is_some() {
            set(&member.handle, None);
        }
    }
    files
}

/// `_restore_group`'s decisions: the members to undo, or the refusal when any changed since.
fn plan_group(store: &Path, label: String, logged: Logged) -> Result<Plan, Outcome> {
    let Some(id) = logged.group.clone() else {
        return Err(refusal(
            "",
            &format!(
                "the curation log entry of {label} names no group to restore, so nothing was restored"
            ),
        ));
    };
    let members = group_members(store, &id)?;
    if let Some(outside) = members
        .iter()
        .flat_map(|m| [Some(m.handle.as_str()), m.from.as_deref()])
        .flatten()
        .find(|rel| !below_store(rel))
    {
        return Err(refusal(
            "",
            &format!(
                "the curation log names {outside}, which is not a file of the store, so nothing was restored"
            ),
        ));
    }
    let mut moved = Vec::new();
    let mut kept = Vec::new();
    let mut any_listing = false;
    let mut dropped = false;
    for member in members {
        let listing = is_index_readme(&member.handle);
        any_listing |= listing;
        let is_current = current(store, &member)?;
        if !listing && !is_current {
            moved.push(member.handle);
        } else if listing && !is_current {
            dropped = true;
        } else {
            kept.push(member);
        }
    }
    if !moved.is_empty() {
        return Err(refusal(
            "",
            &format!(
                "{} changed since {}, so nothing was restored: restore or edit those files by hand",
                moved.join(", "),
                logged.action
            ),
        ));
    }
    let rebuild = !any_listing || dropped;
    // A refusal with a message (`Stop::Message`) is answered by the write path, after the undo.
    if rebuild
        && matches!(
            check_index_after(store, &after_undo(&kept)),
            Err(Stop::Unsupported)
        )
    {
        return Err(refusal(
            "",
            "the index cannot be rebuilt from the restored files, so nothing was restored: run mem check",
        ));
    }
    group_writable(store, &kept)?;
    Ok(Plan {
        path: store.to_owned(),
        log_folder: store.to_owned(),
        log_handle: String::new(),
        label,
        scope: "note",
        stderr: String::new(),
        logged,
        group: Some(Group {
            members: kept,
            rebuild,
        }),
    })
}

/// The refusal for a folder or log this process cannot write.
fn unwritable(path: &Path) -> Outcome {
    refusal(
        "",
        &format!(
            "cannot write {}, so nothing was restored: check its permissions",
            path.display()
        ),
    )
}

/// The log in `folder`, or its folder when there is none yet, can be written.
fn log_writable(folder: &Path) -> Result<(), Outcome> {
    let log = folder.join(CURATION_LOG);
    let target = if files::is_file(&log) {
        log.as_path()
    } else {
        folder
    };
    if platform_files::can_write(target) {
        Ok(())
    } else {
        Err(unwritable(target))
    }
}

fn group_writable(store: &Path, members: &[GroupMember]) -> Result<(), Outcome> {
    log_writable(store)?;
    let locked = members
        .iter()
        .flat_map(|member| {
            [
                member.handle.as_str(),
                member.from.as_deref().unwrap_or(&member.handle),
            ]
        })
        .filter_map(|rel| store.join(rel).parent().map(Path::to_path_buf))
        .chain([store.to_owned()])
        .find(|folder| !platform_files::can_write(folder));
    locked.map_or(Ok(()), |folder| Err(unwritable(&folder)))
}

fn skipped_line(entry: &Logged) -> String {
    if entry.skipped > 0 {
        format!(
            "mem: skipped {} unreadable lines in the curation log\n",
            entry.skipped
        )
    } else {
        String::new()
    }
}

fn plan_synthesis(store: &Path, reference: &str) -> Result<Plan, Outcome> {
    let Some((handle, path)) = synthesis_of(store, reference) else {
        return Err(refusal("", &format!("no synthesis named {reference}")));
    };
    let folder = store.join(SYNTHESES_DIR);
    let entry = last_logged(&folder, &handle)?;
    let rel = format!("{SYNTHESES_DIR}/{handle}.md");
    if let Some(group) = newest_group(store, &rel, &path, entry.as_ref())? {
        return plan_group(store, format!("s:{handle}"), group);
    }
    let Some(logged) = entry else {
        return Err(refusal(
            "",
            &format!("no logged text for s:{handle}: nothing to restore"),
        ));
    };
    Ok(Plan {
        path,
        log_folder: folder,
        label: format!("s:{handle}"),
        log_handle: handle,
        scope: "synthesis",
        stderr: skipped_line(&logged),
        logged,
        group: None,
    })
}

fn plan_note(store: &Path, path: PathBuf, rel: &str) -> Result<Plan, Outcome> {
    let label = note_handle(rel).to_owned();
    let Some(logged) = last_logged(store, rel)? else {
        return Err(refusal(
            "",
            &format!("no logged text for {label}: nothing to restore"),
        ));
    };
    if logged.grouped {
        return plan_group(store, label, logged);
    }
    Ok(Plan {
        path,
        log_folder: store.to_owned(),
        log_handle: rel.to_owned(),
        label,
        scope: "note",
        stderr: String::new(),
        logged,
        group: None,
    })
}

/// `_writable_store`, then the record the handle names.
fn decide(req: &Request) -> Result<Plan, Outcome> {
    if !config::is_store(req.store) {
        return Err(refusal(
            "",
            "restore writes to the store, which is read-only: it has no mem-store.yaml (create a store with \"mem init\").",
        ));
    }
    if let Some(problem) = unlisted_folder(req.store) {
        return Err(refusal("", &problem));
    }
    let plan = match &req.named {
        Named::Synthesis => plan_synthesis(req.store, req.handle),
        Named::Note(path, rel) => plan_note(req.store, path.clone(), rel),
    }?;
    if plan.group.is_none() {
        writable(&plan)?;
    }
    Ok(plan)
}

/// The file is replaced through a temporary file in its folder, and the log is appended to.
fn writable(plan: &Plan) -> Result<(), Outcome> {
    log_writable(&plan.log_folder)?;
    match plan.path.parent() {
        Some(folder) if !platform_files::can_write(folder) => Err(unwritable(folder)),
        _ => Ok(()),
    }
}

/// `_restore_member`: one file of the group gets its text back (a renamed note moves back with its sources), and
/// the log says so.
fn undo_member(store: &Path, member: &GroupMember, now: &str) -> Result<(), String> {
    let target = store.join(member.from.as_deref().unwrap_or(&member.handle));
    replace_text(&target, &member.before).map_err(|e| e.message)?;
    if let Some(from) = &member.from {
        let renamed = store.join(&member.handle);
        std::fs::remove_file(&renamed).map_err(|e| files::io_error(&renamed, &e).message)?;
        let folder = store.join(SOURCES_DIR);
        let (sources, was) = (folder.join(stem(&member.handle)), folder.join(stem(from)));
        if sources.is_dir() && !was.exists() {
            std::fs::rename(&sources, &was).map_err(|e| rename_message(&sources, &was, e))?;
        }
    }
    log_undone(store, member, now).map_err(|e| e.message)
}

/// `_restore_members`: every member in log order, then the indexes when they are rebuilt.
fn undo_group(store: &Path, group: &Group, now: &str) -> Result<(), String> {
    for member in &group.members {
        undo_member(store, member, now)?;
    }
    if group.rebuild {
        apply_index(store).map_err(|stop| match stop {
            Stop::Message(message) => message,
            Stop::Unsupported => "the index cannot be rebuilt".to_owned(),
        })?;
    }
    Ok(())
}

fn put_back_text(plan: &Plan, now: &str) -> Result<(), String> {
    match &plan.group {
        Some(group) => undo_group(&plan.path, group, now),
        None => put_back_in(
            &plan.path,
            &plan.log_folder,
            &plan.log_handle,
            &plan.logged,
            now,
        )
        .map_err(|error| error.message),
    }
}

fn apply(req: &Request, plan: &Plan) -> Outcome {
    // Python stamps the undo marker with the real clock, whatever `MEM_TEST_CLOCK` pins
    if let Err(message) = put_back_text(plan, &usage::utc_now()) {
        return refusal(&plan.stderr, &message);
    }
    let entry = [
        ("cmd", Json::Str("restore".to_owned())),
        ("scope", Json::Str(plan.scope.to_owned())),
    ];
    usage::log_usage(
        Some(req.store),
        &entry,
        req.env,
        &usage::utc_stamp(req.env),
        Some(req.cwd),
    );
    let files = plan.group.as_ref().map_or(String::new(), |group| {
        format!(" ({} files)", group.members.len())
    });
    done(
        format!(
            "{}\trestored to before {} of {}{files}\n",
            plan.label, plan.logged.action, plan.logged.day
        ),
        plan.stderr.clone(),
        0,
    )
}

/// `mem restore` of a synthesis or a note of the store. Nothing is written, and no lock is taken, when the answer
/// is [`Outcome::Defer`].
#[must_use]
pub fn restore_record(req: &Request) -> Outcome {
    if let Err(Outcome::Defer(why)) = decide(req) {
        return Outcome::Defer(why);
    }
    // A deferral that only shows under the lock (another writer changed the record in between) is the pattern of
    // `run_locked`, which documents it.
    run_locked(req.env, || match decide(req) {
        Ok(plan) => Ok(apply(req, &plan)),
        Err(answer) => Ok(answer),
    })
}

#[cfg(test)]
mod tests {
    use super::{Request, decide, named_record, synthesis_of};
    use crate::config::Env;
    use crate::memories::Outcome;
    use crate::notes::test_support::write;
    use std::path::Path;

    fn entry(handle: &str, extra: &str) -> String {
        format!(
            "{{\"t\": \"2026-12-01T10:00:00Z\", \"action\": \"edit\", \"handle\": \"{handle}\", \"before\": \"old\"{extra}}}\n"
        )
    }

    fn refused(outcome: Outcome) -> String {
        match outcome {
            Outcome::Done { stderr, code, .. } => {
                assert_eq!(code, 2);
                stderr
            }
            Outcome::Defer(why) => panic!("handed over: {why:?}"),
        }
    }

    fn store() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "mem-store.yaml", "{}\n");
        write(dir.path(), "syntheses/topic-one.md", "now\n");
        write(
            dir.path(),
            "knowledge/a/alpha.md",
            "---\ntitle: A\n---\nnow\n",
        );
        dir
    }

    fn plan(store: &Path, handle: &str) -> Result<super::Plan, Outcome> {
        let env = Env::default();
        let named = named_record(Some(store), handle).expect("names a record");
        decide(&Request {
            env: &env,
            cwd: store,
            store,
            handle,
            named,
        })
    }

    #[test]
    fn a_section_or_a_bad_handle_names_no_synthesis() {
        let dir = store();
        assert!(synthesis_of(dir.path(), "s:topic-one").is_some());
        assert!(synthesis_of(dir.path(), "s:topic-one#").is_some());
        for bad in ["s:topic-one#part", "s:nope", "s:Topic-One", "s:", "s:a--b"] {
            assert!(synthesis_of(dir.path(), bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_newest_entry_of_the_record_is_planned_with_its_own_log() {
        let dir = store();
        write(
            dir.path(),
            "syntheses/.curation-log",
            &entry("topic-one", ""),
        );
        write(
            dir.path(),
            ".curation-log",
            &entry("knowledge/a/alpha.md", ""),
        );
        let synthesis = plan(dir.path(), "s:topic-one").ok().unwrap();
        assert_eq!(
            (
                synthesis.label.as_str(),
                synthesis.scope,
                synthesis.log_handle.as_str()
            ),
            ("s:topic-one", "synthesis", "topic-one")
        );
        let note = plan(dir.path(), "alpha").ok().unwrap();
        assert_eq!(
            (note.label.as_str(), note.scope, note.log_handle.as_str()),
            ("alpha", "note", "knowledge/a/alpha.md")
        );
        assert_eq!(note.log_folder, dir.path());
    }

    #[test]
    fn a_missing_entry_and_a_missing_marker_are_refused_in_pythons_words() {
        let dir = store();
        let said = refused(plan(dir.path(), "alpha").err().unwrap());
        assert_eq!(said, "mem: no logged text for alpha: nothing to restore\n");
        let said = refused(plan(dir.path(), "s:nope").err().unwrap());
        assert_eq!(said, "mem: no synthesis named s:nope\n");
        std::fs::remove_file(dir.path().join("mem-store.yaml")).unwrap();
        assert!(refused(plan(dir.path(), "s:topic-one").err().unwrap()).contains("read-only"));
    }

    fn group_line(handle: &str, after: &str) -> String {
        entry(
            handle,
            &format!(", \"group\": \"g\", \"after\": \"{after}\""),
        )
    }

    #[test]
    fn a_group_with_a_changed_file_is_refused_naming_the_files() {
        let dir = store();
        write(
            dir.path(),
            ".curation-log",
            &(group_line("knowledge/a/alpha.md", "0") + &group_line("knowledge/a/beta.md", "0")),
        );
        let said = refused(plan(dir.path(), "alpha").err().unwrap());
        assert_eq!(
            said,
            "mem: knowledge/a/alpha.md, knowledge/a/beta.md changed since edit, so nothing was restored: restore or edit those files by hand\n"
        );
    }

    #[test]
    fn a_group_of_files_as_the_action_left_them_is_planned_in_log_order() {
        let dir = store();
        write(dir.path(), "knowledge/a/README.md", "listing\n");
        let digest = crate::platform::file_journal::sha256_hex;
        let alpha = digest(b"---\ntitle: A\n---\nnow\n");
        write(
            dir.path(),
            ".curation-log",
            &(group_line("knowledge/a/README.md", &digest(b"listing\n"))
                + &group_line("knowledge/a/alpha.md", &alpha)),
        );
        let planned = plan(dir.path(), "alpha").ok().unwrap();
        let group = planned.group.unwrap();
        let handles: Vec<_> = group.members.iter().map(|m| m.handle.as_str()).collect();
        assert_eq!(handles, ["knowledge/a/README.md", "knowledge/a/alpha.md"]);
        // a listing as the action left it is not rebuilt; one that changed would be
        assert!(!group.rebuild);
    }

    #[test]
    fn the_index_is_judged_on_the_texts_the_undo_puts_back() {
        let dir = store();
        let paper = "literature/a/p.md";
        write(dir.path(), "topics.yaml", "a: {}\n");
        let text = |year: &str| format!("---\ntitle: P\nyear: {year}\n---\nB\n");
        write(dir.path(), paper, &text("2020"));
        let big = text(&"9".repeat(40)).replace('\n', "\\n");
        let digest = crate::platform::file_journal::sha256_hex(text("2020").as_bytes());
        let log = format!(
            "{{\"t\": \"2026-12-01T10:00:00Z\", \"action\": \"edit\", \"handle\": \"{paper}\", \"before\": \"{big}\", \"group\": \"g\", \"after\": \"{digest}\"}}\n"
        );
        write(dir.path(), ".curation-log", &log);
        assert!(refused(plan(dir.path(), "p").err().unwrap()).contains("nothing was restored"));
    }

    #[test]
    fn a_group_of_another_kind_goes_to_python() {
        let dir = store();
        write(
            dir.path(),
            ".curation-log",
            &entry("knowledge/a/alpha.md", ", \"group\": 7"),
        );
        assert!(refused(plan(dir.path(), "alpha").err().unwrap()).contains("nothing was restored"));
    }

    #[test]
    fn python_stem_drops_one_suffix_unless_the_name_is_all_dot() {
        use super::stem;
        assert_eq!(stem("knowledge/a/x.y.md"), "x.y");
        assert_eq!(stem("a/.md"), ".md");
        assert_eq!(stem("a/b."), "b.");
        assert_eq!(stem("b"), "b");
    }
}
