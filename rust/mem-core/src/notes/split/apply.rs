//! `mem synthesis split --preview FILE` and `--apply FILE [--group ID]` (`commands/split.py` `_run`,
//! `split_transaction.apply_split` and `_write`): the decisions first (the proposal, the group, the plan), then
//! the effects under the journal lock in Python's order (the pending journal, the plan again, the conflicts, the
//! group's receipt, the journal, the files and the receipt).
//!
//! The native-or-Python decision is made from a read before the lock; the command reads again under the lock as
//! Python does, and hands the call over if that read gives something this port does not judge: the folder and the
//! lock file it leaves are the ones Python takes itself. A refusal Python words and this port words is printed with
//! its exit code 2; everything else is [`Outcome::Defer`].

use super::candidate::{json, json_list};
use super::prepare::{Change as Planned, Plan, prepare};
use super::proposal::{Proposal, read};
use super::receipt::{self, HISTORY, is_group};
use super::{no_links, reply};
use crate::config::Env;
use crate::files;
use crate::memories::{Deferral, Outcome, defer_unported, done, writable_store};
use crate::platform::file_journal::{Change, FileJournal, JournalError, SPLIT_VERSION, sha256_hex};
use crate::platform::{files as platform_files, safe_io};
use base64::Engine;
use std::path::{Path, PathBuf};

use crate::platform::store_write::SPLIT_FOLDER as JOURNAL_FOLDER;
const BUSY: &str = "another file operation or recovery is running";

/// What the call asks.
pub struct Request<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    pub file: &'a str,
    /// `--group`.
    pub group: Option<&'a str>,
    pub today: &'a str,
    /// A fresh 32-character lowercase hexadecimal group id, for a call without `--group`; `None` when the caller
    /// has no source of randomness.
    pub new_group: &'a dyn Fn() -> Option<String>,
}

/// How the work under the lock ended.
pub(super) enum Step {
    /// Python's exit 2 (`mem: MESSAGE`).
    Stop(String),
    Defer(&'static str),
    /// A deferral decided by `prepare`, with its own kind and reason.
    Handed(Deferral),
    Written,
}

impl Step {
    /// Python's exit 2 with `mem: MESSAGE`.
    pub(super) fn stop(message: &str) -> Step {
        Step::Stop(format!("mem: {message}\n"))
    }
}

/// `_member` for a path of the plan: `syntheses/NAME.md` or `knowledge/TOPIC/NAME.md` (not a README), with no hidden
/// part, no link on its way; names this port would have to quote or escape differently are refused too.
fn is_member(root: &Path, rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    let named = |name: &str| name.len() > ".md".len() && name.as_bytes().ends_with(b".md");
    let shape = match parts.as_slice() {
        ["syntheses", name] => named(name),
        ["knowledge", _, name] => named(name) && *name != "README.md",
        _ => false,
    };
    shape
        && parts.iter().all(|part| {
            !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
        && no_links(root, &parts)
}

/// The receipt path for a valid group; `None` when a link lies on its way (Python raises there with its own text).
fn receipt_path(root: &Path, group: &str) -> Option<PathBuf> {
    receipt::path_of(root, group).ok()
}

/// The JSON text of the receipt `apply_split` writes (`json.dumps` of the dict, default separators).
fn receipt_json(group: &str, changes: &[Planned]) -> String {
    let b64 = |data: &[u8]| json(&base64::engine::general_purpose::STANDARD.encode(data));
    let entries: Vec<String> = changes
        .iter()
        .map(|c| {
            let original = c.old.as_deref().map_or("null".to_owned(), b64);
            format!(
                "{{\"path\": {}, \"original\": {original}, \"after\": {}, \"digest\": {}}}",
                json(&c.rel),
                b64(&c.new),
                json(&sha256_hex(&c.new))
            )
        })
        .collect();
    format!(
        "{{\"version\": 1, \"group\": {}, \"state\": \"applied\", \"entries\": [{}]}}",
        json(group),
        entries.join(", ")
    )
}

/// What `_write` puts in the journal: the files, then the receipt.
fn journal_changes(root: &Path, plan: &Plan, receipt: &Path, group: &str) -> Vec<Change> {
    let mut all: Vec<Change> = plan
        .changes
        .iter()
        .map(|c| Change {
            path: root.join(&c.rel),
            original: c.old.clone(),
            after: Some(c.new.clone()),
        })
        .collect();
    all.push(Change {
        path: receipt.to_path_buf(),
        original: None,
        after: Some(receipt_json(group, &plan.changes).into_bytes()),
    });
    all
}

/// How a file is put on disk; the tests inject failures.
pub(super) type Replace<'a> = dyn Fn(&Path, &[u8]) -> Result<(), PutError> + 'a;

/// What a failed put names: the path Python's call that failed names (a folder from its `mkdir`, else the file).
pub(super) struct PutError {
    path: PathBuf,
    error: std::io::Error,
}

/// The folder of a file, then the file: private (0700 and 0600) for the receipt, as `_write` makes them.
pub(super) fn put(root: &Path, path: &Path, data: &[u8]) -> Result<(), PutError> {
    let folder = path.parent().unwrap_or(root);
    let private = folder == root.join(HISTORY);
    // Python's `mkdir` is `CreateDirectoryW` on Windows: its failures read `[WinError N]`, not the C runtime's `[Errno N]`.
    let named = |error: std::io::Error| PutError {
        path: folder.to_path_buf(),
        error: if cfg!(windows) {
            files::Win32Error::wrap(error)
        } else {
            error
        },
    };
    if folder.exists() && !folder.is_dir() {
        // `mkdir(exist_ok=True)` on a file: the real call gives the error, naming the folder
        std::fs::create_dir(folder).map_err(named)?;
    }
    if private {
        platform_files::private_dir(folder).map_err(named)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))
                .map_err(named)?;
        }
    } else {
        std::fs::create_dir_all(folder).map_err(named)?;
    }
    safe_io::replace_file(path, data, private.then_some(0o600)).map_err(|error| PutError {
        path: path.to_path_buf(),
        error,
    })
}

/// `_write`: publish the journal, replace each file with `replace` (delete it when it has no replacement), roll back
/// and clear on a failure, clear when done.
pub(super) fn write(root: &Path, journal: &FileJournal, all: &[Change], replace: &Replace) -> Step {
    if let Err(error) = journal.publish(all) {
        return Step::stop(&error.message);
    }
    // a race fallback: `apply` decided every chain before the lock; a link made since rolls back and clears
    // first, so Python re-runs on the original state
    let failure = all.iter().find_map(|change| {
        safe_io::refuse_symlink_chain(root, &change.path)
            .map_err(|_| None)
            .and_then(|()| {
                match &change.after {
                    Some(after) => replace(&change.path, after),
                    None => std::fs::remove_file(&change.path).map_err(|error| PutError {
                        path: change.path.clone(),
                        error,
                    }),
                }
                .map_err(|e| Some(files::io_error(&e.path, &e.error).message))
            })
            .err()
    });
    if let Some(message) = failure {
        let undone = journal
            .rollback()
            .and_then(|()| journal.clear().map_err(JournalError::from));
        return match (undone, message) {
            (Err(_), _) => Step::stop("split recovery pending after rollback failure"),
            (Ok(()), Some(message)) => Step::stop(&message),
            (Ok(()), None) => Step::Defer("a path Python refuses with its own text"),
        };
    }
    match journal.clear() {
        Ok(()) => Step::Written,
        Err(error) => Step::stop(&error.message),
    }
}

/// The work under the lock: the pending journal, the plan, the conflicts, the receipt and the writes.
fn locked(
    req: &Request,
    root: &Path,
    journal: &FileJournal,
    (proposal, group): (&Proposal, &str),
) -> Step {
    match journal.pending() {
        Err(_) => return Step::Defer("a journal path Python refuses"),
        Ok(true) => return Step::stop("split recovery is pending"),
        Ok(false) => {}
    }
    let plan = match prepare(root, proposal, req.today, req.env) {
        Ok(plan) => plan,
        Err(Outcome::Done { stderr, .. }) => return Step::Stop(stderr),
        Err(Outcome::Defer(why)) => return Step::Handed(why),
    };
    if !plan.conflicts.is_empty() {
        return Step::stop("split has conflicts");
    }
    if !plan.changes.iter().all(|c| is_member(root, &c.rel)) {
        return Step::Defer("a member path Python refuses with its own text");
    }
    let Some(receipt) = receipt_path(root, group) else {
        return Step::Defer("a link on the receipt path");
    };
    if std::fs::symlink_metadata(&receipt).is_ok() {
        return Step::stop(&format!("split group already used: {group}"));
    }
    let all = journal_changes(root, &plan, &receipt, group);
    write(root, journal, &all, &|path, data| put(root, path, data))
}

/// No component of any file the apply writes (each change, the receipt) is a link: Python raises there at write
/// time, so it answers the call.
fn write_targets_are_clear(root: &Path, plan: &Plan, group: &str) -> bool {
    plan.changes
        .iter()
        .map(|c| root.join(&c.rel))
        .chain(receipt_path(root, group))
        .all(|path| safe_io::refuse_symlink_chain(root, &path).is_ok())
}

/// The answer of `--preview FILE` for the store at `store`.
#[must_use]
pub fn preview(store: &Path, env: &Env, file: &str, today: &str) -> Outcome {
    let root = files::resolve(store);
    let planned = read(file).and_then(|proposal| prepare(&root, &proposal, today, env));
    match planned {
        Err(outcome) => outcome,
        Ok(plan) => reply(&format!(
            "{{\"original\": {}, \"retained\": {}, \"moved\": {}, \"destination\": {}, \"moves\": {}, \
             \"conflicts\": {}}}",
            json(&plan.original),
            json(&plan.parent_text),
            json(&plan.child_text),
            json(&plan.destination),
            json_list(plan.moves.iter().map(String::as_str)),
            json_list(plan.conflicts.iter().map(String::as_str)),
        )),
    }
}

/// The group the call uses, once the proposal is read: the given one (valid, its receipt path free of links) or a
/// new one.
fn group_of(req: &Request, root: &Path) -> Result<String, Outcome> {
    let group = match req.group {
        Some(group) if !is_group(group) => {
            return Err(done(
                String::new(),
                "mem: invalid split group\n".to_owned(),
                2,
            ));
        }
        Some(group) => group.to_owned(),
        None => (req.new_group)().ok_or_else(|| Outcome::unported("no source of randomness"))?,
    };
    match receipt_path(root, &group) {
        Some(_) => Ok(group),
        None => defer_unported("a link on the receipt path"),
    }
}

/// Runs `mem synthesis split --apply FILE`: the answer, or `Defer` before the lock for a call Python must answer.
#[must_use]
pub fn apply(req: &Request) -> Outcome {
    let store = match writable_store(req.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let root: PathBuf = files::resolve(store);
    if root.to_str().is_none() {
        return Outcome::unported("a store path that is not UTF-8");
    }
    let proposal = match read(req.file) {
        Ok(proposal) => proposal,
        Err(outcome) => return outcome,
    };
    let group = match group_of(req, &root) {
        Ok(group) => group,
        Err(outcome) => return outcome,
    };
    // the plan read before the lock: only a deferral stops the call here, a refusal is worded under the lock
    match prepare(&root, &proposal, req.today, req.env) {
        Err(Outcome::Defer(why)) => return Outcome::Defer(why),
        Ok(plan) if !plan.changes.iter().all(|c| is_member(&root, &c.rel)) => {
            return Outcome::byte_exact("a member path Python refuses with its own text");
        }
        Ok(plan) if !write_targets_are_clear(&root, &plan, &group) => {
            return Outcome::byte_exact("a link on a path Python refuses at write time");
        }
        _ => {}
    }
    finish(&root, &group, |journal| {
        locked(req, &root, journal, (&proposal, &group))
    })
}

/// Runs `under_lock` with the split journal's lock held and answers: `written` on standard output when it wrote.
pub(super) fn finish(
    root: &Path,
    written: &str,
    under_lock: impl FnOnce(&FileJournal) -> Step,
) -> Outcome {
    if root.to_str().is_none() {
        return Outcome::unported("a store path that is not UTF-8");
    }
    let Ok(journal) = FileJournal::new(root, JOURNAL_FOLDER, SPLIT_VERSION) else {
        return Outcome::unported("a journal Python refuses");
    };
    // read-only: a symlink in the journal's path is Python's to word, before any folder or lock file is made
    if journal.pending().is_err() {
        return Outcome::unported("a journal path Python refuses");
    }
    let step = match journal.locked(|| under_lock(&journal)) {
        Ok(step) => step,
        Err(error) if error.message == BUSY => Step::stop(BUSY),
        Err(_) => Step::Defer("a lock Python words itself"),
    };
    match step {
        Step::Defer(why) => Outcome::unported(why),
        Step::Handed(why) => Outcome::Defer(why),
        Step::Stop(stderr) => done(String::new(), stderr, 2),
        Step::Written => done(format!("{written}\n"), String::new(), 0),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{
        Change, FileJournal, PutError, SPLIT_VERSION, Step, is_member, put, receipt_json, write,
    };
    use crate::notes::split::prepare::Change as Planned;
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    fn setup() -> (tempfile::TempDir, FileJournal, Vec<Change>) {
        let dir = tempfile::tempdir().expect("a folder");
        let root = std::fs::canonicalize(dir.path()).expect("a real path");
        std::fs::write(root.join("a.md"), "a-old").expect("written");
        std::fs::write(root.join("b.md"), "b-old").expect("written");
        let journal = FileJournal::new(&root, ".split-recovery", SPLIT_VERSION).expect("journal");
        let change = |name: &str, old: Option<&str>, new: &str| Change {
            path: root.join(name),
            original: old.map(|o| o.as_bytes().to_vec()),
            after: Some(new.as_bytes().to_vec()),
        };
        let all = vec![
            change("a.md", Some("a-old"), "a-new"),
            change("b.md", Some("b-old"), "b-new"),
            change(".split-history/g.json", None, "receipt"),
        ];
        (dir, journal, all)
    }

    #[test]
    fn the_files_and_the_receipt_are_written_and_the_journal_cleared() {
        let (dir, journal, all) = setup();
        let root = std::fs::canonicalize(dir.path()).expect("a real path");
        let step = journal
            .locked(|| write(&root, &journal, &all, &|path, data| put(&root, path, data)))
            .expect("the lock");
        assert!(matches!(step, Step::Written));
        let read = |name: &str| std::fs::read_to_string(root.join(name)).expect("read");
        assert_eq!(
            (read("a.md"), read("b.md")),
            ("a-new".into(), "b-new".into())
        );
        assert_eq!(read(".split-history/g.json"), "receipt");
        let mode = |name: &str| {
            std::fs::metadata(root.join(name))
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(
            (mode(".split-history"), mode(".split-history/g.json")),
            (0o700, 0o600)
        );
        assert!(!journal.pending().expect("chain"));
    }

    #[test]
    fn a_failed_replace_puts_every_file_back_and_clears_the_journal() {
        let (dir, journal, all) = setup();
        let root = std::fs::canonicalize(dir.path()).expect("a real path");
        let calls = Cell::new(0);
        let failing = |path: &Path, data: &[u8]| {
            calls.set(calls.get() + 1);
            if calls.get() == 3 {
                return Err(PutError {
                    path: path.to_path_buf(),
                    error: std::io::Error::other("disk full"),
                });
            }
            put(&root, path, data)
        };
        let step = journal
            .locked(|| write(&root, &journal, &all, &failing))
            .expect("the lock");
        let Step::Stop(stderr) = step else {
            panic!("the write should stop");
        };
        assert!(stderr.starts_with("mem: "), "{stderr}");
        let read = |name: &str| std::fs::read_to_string(root.join(name)).expect("read");
        assert_eq!(
            (read("a.md"), read("b.md")),
            ("a-old".into(), "b-old".into())
        );
        assert!(!root.join(".split-history/g.json").exists());
        assert!(!journal.pending().expect("chain"));
    }

    #[test]
    fn the_receipt_holds_each_file_before_and_after_as_python_writes_it() {
        let changes = [
            Planned {
                rel: "syntheses/x.md".into(),
                old: None,
                new: b"new".to_vec(),
            },
            Planned {
                rel: "knowledge/t/n.md".into(),
                old: Some(b"old".to_vec()),
                new: b"newer".to_vec(),
            },
        ];
        let text = receipt_json(&"a".repeat(32), &changes);
        let data: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(data["version"], 1);
        assert_eq!(data["state"], "applied");
        assert_eq!(data["entries"][0]["original"], serde_json::Value::Null);
        assert_eq!(data["entries"][0]["after"], "bmV3");
        assert_eq!(data["entries"][1]["original"], "b2xk");
        let digest = super::sha256_hex(b"newer");
        assert_eq!(data["entries"][1]["digest"], digest.as_str());
        assert!(text.starts_with("{\"version\": 1, \"group\": \"aaaa"));
    }

    #[test]
    fn only_synthesis_and_knowledge_notes_are_members() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path();
        for ok in ["syntheses/a.md", "knowledge/t/a-b_1.md"] {
            assert!(is_member(root, ok), "{ok}");
        }
        for bad in [
            "syntheses/.md",
            "syntheses/a.txt",
            "syntheses/sub/a.md",
            "knowledge/a.md",
            "knowledge/t/README.md",
            "knowledge/.t/a.md",
            "literature/t/a.md",
            "syntheses/a b.md",
            "topics.yaml",
        ] {
            assert!(!is_member(root, bad), "{bad}");
        }
    }
}
