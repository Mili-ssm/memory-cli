//! `mem restore` of a record of the store that is no memory: a synthesis (`s:<handle>`) or a note
//! (`commands/memory/moves.py` `cmd_restore`, `_restore_synthesis`, `_restore_store_note`, `_restore_note`): put
//! back the text the record had before its newest logged change that no restore has used yet, and log that it was
//! used.
//!
//! Native for a record whose newest entry is its own. The undo of a group action (a rename, unify or distinct of
//! several files: an entry with a `group`) goes to Python, as does a log this port does not read as Python does.
//! Every decision, the refusals included, is made before the first write; the write lock is taken as in Python,
//! around the decision and the writes.

use super::resolve::{Resolved, handle as note_handle, resolve_note};
use super::synthesis::is_handle;
use crate::config::{self, Env};
use crate::files;
use crate::memories::{Logged, Outcome, done, last_logged, put_back_in, run_locked};
use crate::platform::files as platform_files;
use crate::usage::{self, Json};
use std::path::{Path, PathBuf};

const SYNTHESES_DIR: &str = "syntheses";
const CURATION_LOG: &str = ".curation-log";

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

/// `_synthesis_newest_group`: the store's log names a group action as the newest change to the synthesis.
fn group_to_python(store: &Path, rel: &str) -> Result<(), Outcome> {
    match last_logged(store, rel)? {
        Some(entry) if entry.grouped => Err(Outcome::unported("the undo of a group action")),
        _ => Ok(()),
    }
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
    group_to_python(store, &format!("{SYNTHESES_DIR}/{handle}.md"))?;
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
        return Err(Outcome::unported("the undo of a group action"));
    }
    Ok(Plan {
        path,
        log_folder: store.to_owned(),
        log_handle: rel.to_owned(),
        label,
        scope: "note",
        stderr: String::new(),
        logged,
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
    let plan = match &req.named {
        Named::Synthesis => plan_synthesis(req.store, req.handle),
        Named::Note(path, rel) => plan_note(req.store, path.clone(), rel),
    }?;
    writable(&plan)?;
    Ok(plan)
}

/// Python replaces the file through a temporary file in its folder and then appends to the log: a folder (or an
/// existing log) the process cannot write fails after the decision, with a text holding a random temporary name.
fn writable(plan: &Plan) -> Result<(), Outcome> {
    let log = plan.log_folder.join(CURATION_LOG);
    let log_ok = if files::is_file(&log) {
        platform_files::can_write(&log)
    } else {
        platform_files::can_write(&plan.log_folder)
    };
    let folder_ok = plan.path.parent().is_none_or(platform_files::can_write);
    if folder_ok && log_ok {
        Ok(())
    } else {
        Err(Outcome::unported(
            "a folder or log this process cannot write",
        ))
    }
}

fn apply(req: &Request, plan: &Plan) -> Outcome {
    // Python stamps the undo marker with the real clock, whatever `MEM_TEST_CLOCK` pins
    let written = put_back_in(
        &plan.path,
        &plan.log_folder,
        &plan.log_handle,
        &plan.logged,
        &usage::utc_now(),
    );
    if let Err(error) = written {
        return refusal(&plan.stderr, &error.message);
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
    done(
        format!(
            "{}\trestored to before {} of {}\n",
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

    #[test]
    fn the_undo_of_a_group_action_goes_to_python() {
        let dir = store();
        write(
            dir.path(),
            "syntheses/.curation-log",
            &entry("topic-one", ""),
        );
        write(
            dir.path(),
            ".curation-log",
            &(entry("syntheses/topic-one.md", ", \"group\": \"g\"")
                + &entry("knowledge/a/alpha.md", ", \"group\": \"g\"")),
        );
        for handle in ["s:topic-one", "alpha"] {
            assert!(
                matches!(plan(dir.path(), handle), Err(Outcome::Defer(_))),
                "{handle}"
            );
        }
    }
}
