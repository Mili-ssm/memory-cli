//! `mem synthesis integrate FILE` for a file of `append` and `unit N` rows (`commands/integrate.py` `_run`, `_write`): the decisions
//! first (the rows, the store, the plan), then the effects under the journal lock in Python's order (the lock, the
//! pending journal, the group, the rows, the files and the log through the journal), then the usage line.
//!
//! The native-or-Python decision is made from a read before the lock; the command reads again under the lock as
//! Python does, and hands the call over if that read gives something this port does not judge: the folder and the
//! lock file it leaves are the ones Python takes itself. A refusal of Python's that is worded here is printed with
//! its exit code 2; everything else is [`Outcome::Defer`].

use super::plan::{FileChange, Plan, Unjudged, find_note, plan};
use super::rows::{Row, parse_rows};
use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, defer_unported, done, group_line, writable_store};
use crate::notes::recover::INTEGRATE_FOLDER;
use crate::notes::synthesis::short_digest;
use crate::platform::file_journal::{Change, FileJournal, JournalError, SPLIT_VERSION, sha256_hex};
use crate::platform::{files as platform_files, safe_io};
use crate::py;
use crate::py::json::syntax::{self, Check};
use crate::usage::{self, Json};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use crate::platform::store_write::CURATION_LOG;
const BUSY: &str = "another file operation or recovery is running";

/// What the call asks.
pub struct Request<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub file: &'a str,
    /// `--group`.
    pub group: Option<&'a str>,
    /// `--expect-notes`.
    pub expect_notes: Option<&'a str>,
    pub today: &'a str,
    /// A fresh 32-character lowercase hexadecimal group id, for a call without `--group` (or with an empty one);
    /// `None` when the caller has no source of randomness.
    pub new_group: &'a dyn Fn() -> Option<String>,
}

impl Request<'_> {
    /// `--expect-notes` as Python tests it (`if args.expect_notes`): an empty name is no check.
    fn expected_file(&self) -> Option<&str> {
        self.expect_notes.filter(|file| !file.is_empty())
    }
}

/// How the work under the lock ended.
enum Step {
    /// Python's exit 2 (`mem: MESSAGE`), or `no rows`.
    Stop {
        stdout: String,
        stderr: String,
        code: i32,
    },
    Defer(&'static str),
    Planned {
        plan: Plan,
        group: String,
    },
}

fn refusal(message: &str) -> Step {
    Step::Stop {
        stdout: String::new(),
        stderr: format!("mem: {message}\n"),
        code: 2,
    }
}

/// The text of a file as Python's `read_text(encoding="utf-8")` gives it; `None` for any read error.
fn read_lines_file(path: &str) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(py::universal_newlines(&String::from_utf8(bytes).ok()?))
}

/// `json.loads(Path(file).read_text(encoding="utf-8"))`: the value, or Python's refusal text (an `OSError` or a
/// `JSONDecodeError`); `Err` when this port cannot word what Python answers.
fn expected_digests(file: &str) -> Result<Result<serde_json::Value, String>, Unjudged> {
    let path = Path::new(file);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            let shown = files::path_text(path).ok_or(Unjudged)?;
            return Ok(Err(files::io_error(Path::new(&shown), &error).message));
        }
    };
    let text = py::universal_newlines(&String::from_utf8(bytes).map_err(|_| Unjudged)?);
    match serde_json::from_str(&text) {
        Ok(value) => Ok(Ok(value)),
        Err(_) => match syntax::check(&text) {
            Check::Refused(message) => Ok(Err(message)),
            Check::Valid | Check::Beyond(_) => Err(Unjudged),
        },
    }
}

/// `_check_notes`: `Err(message)` for the first note that changed or has no expected digest.
fn check_notes(root: &Path, rows: &[Row], file: &str) -> Result<Result<(), String>, Unjudged> {
    let expected = match expected_digests(file)? {
        Ok(expected) => expected,
        Err(message) => return Ok(Err(message)),
    };
    let serde_json::Value::Object(expected) = expected else {
        return Ok(Err("expected notes must be a JSON object".to_owned()));
    };
    for row in rows {
        let digest = expected.get(&row.note).and_then(serde_json::Value::as_str);
        let valid = digest.filter(|d| {
            d.len() == 10
                && d.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        let matches = match (valid, find_note(root, &row.note)) {
            (Some(digest), Ok(rel)) => {
                let bytes = std::fs::read(root.join(rel)).map_err(|_| Unjudged)?;
                short_digest(&bytes) == digest
            }
            _ => false,
        };
        if !matches {
            return Ok(Err(format!(
                "note changed or missing expected digest: {}",
                row.note
            )));
        }
    }
    Ok(Ok(()))
}

/// `_check_group`: the refusal for a group that is not valid or was committed already; `Err` when the log cannot be
/// judged.
fn check_group(root: &Path, group: &str) -> Result<Option<&'static str>, Unjudged> {
    let valid = group.len() == 32
        && group
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !valid {
        return Ok(Some("invalid integration group"));
    }
    let log = root.join(CURATION_LOG);
    safe_io::refuse_symlink_chain(root, &log).map_err(|_| Unjudged)?;
    // `log_entries`: an unreadable log is empty; text that is not UTF-8 is an error Python words itself
    let Ok(bytes) = std::fs::read(&log) else {
        return Ok(None);
    };
    let text = py::universal_newlines(&String::from_utf8(bytes).map_err(|_| Unjudged)?);
    for line in text.split('\n').filter(|line| line.contains(group)) {
        let entry: serde_json::Value = serde_json::from_str(line).map_err(|_| Unjudged)?;
        let named = |key: &str| entry.get(key).and_then(serde_json::Value::as_str);
        if named("handle").is_some() && named("group") == Some(group) {
            return Ok(Some("integration group already committed"));
        }
    }
    Ok(None)
}

/// `_synthesis_require_writable` and `_logged_changes_unchanged`: the refusal for a file that cannot be written or
/// changed since it was read.
fn unwritable(root: &Path, changes: &[FileChange]) -> Result<Option<String>, Unjudged> {
    let locked: Vec<&str> = changes
        .iter()
        .filter(|c| {
            let path = root.join(&c.rel);
            !platform_files::can_write(&path)
                || !path.parent().is_some_and(platform_files::can_write)
        })
        .map(|c| c.rel.rsplit('/').next().unwrap_or(""))
        .collect();
    if !locked.is_empty() {
        return Ok(Some(format!("not writable: {}", locked.join(", "))));
    }
    for change in changes {
        let now = std::fs::read(root.join(&change.rel)).map_err(|_| Unjudged)?;
        if now != change.old {
            let name = change.rel.rsplit('/').next().unwrap_or("");
            return Ok(Some(format!(
                "{name} changed since it was read, so nothing was written: run the command again"
            )));
        }
    }
    Ok(None)
}

/// The journal's `publish` list: the files, then the log with the group's entries added.
fn writes(
    root: &Path,
    journal: &FileJournal,
    changes: &[FileChange],
    (group, now): (&str, &str),
) -> Result<Vec<Change>, Step> {
    let log = root.join(CURATION_LOG);
    let old_log = journal
        .read_original(&log)
        .map_err(|e| refusal(&e.message))?;
    let mut entries = String::new();
    for change in changes {
        let before = String::from_utf8(change.old.clone())
            .map_err(|_| Step::Defer("a file that is not UTF-8"))?;
        entries.push_str(&group_line(
            now,
            "integrate",
            (&change.rel, group),
            (&before, &sha256_hex(&change.new)),
        ));
    }
    let mut prefix = old_log.clone().unwrap_or_default();
    if !prefix.is_empty() && !prefix.ends_with(b"\n") {
        prefix.push(b'\n');
    }
    prefix.extend_from_slice(entries.as_bytes());
    let mut all: Vec<Change> = changes
        .iter()
        .map(|c| Change {
            path: root.join(&c.rel),
            original: Some(c.old.clone()),
            after: Some(c.new.clone()),
        })
        .collect();
    all.push(Change {
        path: log,
        original: old_log,
        after: Some(prefix),
    });
    Ok(all)
}

/// `_write`: publish the journal, replace each file with `replace`, roll back and clear on a failure, clear when
/// done.
fn write(
    root: &Path,
    journal: &FileJournal,
    changes: &[FileChange],
    (group, now): (&str, &str),
    replace: &dyn Fn(&Path, &[u8]) -> std::io::Result<()>,
) -> Result<(), Step> {
    if let Some(why) =
        unwritable(root, changes).map_err(|_| Step::Defer("a file Python reads differently"))?
    {
        return Err(refusal(&why));
    }
    let all = writes(root, journal, changes, (group, now))?;
    journal.publish(&all).map_err(|e| refusal(&e.message))?;
    // a race fallback: `decide` refused a symlink chain already; this one rolls back and clears first, so Python
    // re-runs on the original state
    let failure = all.iter().find_map(|change| {
        let after = change.after.as_deref().unwrap_or_default();
        safe_io::refuse_symlink_chain(root, &change.path)
            .map_err(|_| None)
            .and_then(|()| {
                replace(&change.path, after)
                    .map_err(|e| Some(files::io_error(&change.path, &e).message))
            })
            .err()
    });
    if let Some(message) = failure {
        let undone = journal
            .rollback()
            .and_then(|()| journal.clear().map_err(JournalError::from));
        return Err(match (undone, message) {
            (Err(_), _) => refusal("integration recovery pending after rollback failure"),
            (Ok(()), Some(message)) => refusal(&message),
            (Ok(()), None) => Step::Defer("a path Python refuses with its own text"),
        });
    }
    journal.clear().map_err(|e| refusal(&e.message))
}

/// The work under the lock: the pending journal, the group, the rows, the plan and the writes.
fn locked(req: &Request, root: &Path, journal: &FileJournal, rows: &[Row], group: &str) -> Step {
    match journal.pending() {
        Err(_) => return Step::Defer("a journal path Python refuses"),
        Ok(true) => return refusal("integration recovery is pending"),
        Ok(false) => {}
    }
    match check_group(root, group) {
        Err(Unjudged) => return Step::Defer("a curation log this port reads differently"),
        Ok(Some(why)) => return refusal(why),
        Ok(None) => {}
    }
    if rows.is_empty() {
        return Step::Stop {
            stdout: "no rows\n".to_owned(),
            stderr: String::new(),
            code: 0,
        };
    }
    if let Some(file) = req.expected_file() {
        match check_notes(root, rows, file) {
            Err(Unjudged) => return Step::Defer("digests this port reads differently"),
            Ok(Err(why)) => return refusal(&why),
            Ok(Ok(())) => {}
        }
    }
    let Ok(planned) = plan(root, rows, req.env, req.today) else {
        return Step::Defer("a store Python reads differently");
    };
    if planned.applied > 0 {
        let now = usage::utc_stamp(req.env);
        if let Err(step) = write(
            root,
            journal,
            &planned.changes,
            (group, &now),
            &|path, data| safe_io::replace_file(path, data, None),
        ) {
            return step;
        }
    }
    Step::Planned {
        plan: planned,
        group: group.to_owned(),
    }
}

/// A write target with a symlink in its path: Python raises there at write time, so it answers the call.
fn write_path_is_unsafe(root: &Path, plan: &Plan) -> bool {
    plan.applied > 0
        && plan
            .changes
            .iter()
            .map(|c| root.join(&c.rel))
            .chain([root.join(CURATION_LOG)])
            .any(|path| safe_io::refuse_symlink_chain(root, &path).is_err())
}

/// The rows of the file and the plan Python would make, read before any side effect; `Err` is the answer when the
/// call stops there.
fn decide(req: &Request, root: &Path) -> Result<Vec<Row>, Outcome> {
    let Some(text) = read_lines_file(req.file) else {
        return defer_unported("a rows file Python reads or refuses in its own words");
    };
    let (rows, bad) = parse_rows(&text);
    if !bad.is_empty() {
        let lines = bad.iter().fold(String::new(), |mut all, m| {
            let _ = writeln!(all, "mem: {m}");
            all
        });
        return Err(done(String::new(), lines, 2));
    }
    if req
        .expected_file()
        .is_some_and(|f| expected_digests(f).is_err())
    {
        return defer_unported("digests this port reads differently");
    }
    if !rows.is_empty() {
        match plan(root, &rows, req.env, req.today) {
            Err(Unjudged) => return defer_unported("a store Python reads differently"),
            Ok(planned) if write_path_is_unsafe(root, &planned) => {
                return defer_unported("a symlink in a path Python refuses at write time");
            }
            Ok(_) => {}
        }
    }
    Ok(rows)
}

/// Runs `mem synthesis integrate FILE`: the answer, or `Defer` before the lock for a call Python must answer.
#[must_use]
pub fn integrate_rows(req: &Request) -> Outcome {
    let store = match writable_store(req.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let root: PathBuf = files::resolve(store);
    if root.to_str().is_none() {
        return Outcome::unported("a store path that is not UTF-8");
    }
    let rows = match decide(req, &root) {
        Ok(rows) => rows,
        Err(outcome) => return outcome,
    };
    // `--group ""` is no group, as Python's `args.group or uuid4().hex`
    let Some(group) = req
        .group
        .filter(|g| !g.is_empty())
        .map(str::to_owned)
        .or_else(req.new_group)
    else {
        return Outcome::unported("no source of randomness");
    };
    let Ok(journal) = FileJournal::new(&root, INTEGRATE_FOLDER, SPLIT_VERSION) else {
        return Outcome::unported("a journal Python refuses");
    };
    // read-only: a symlink in the journal's path is Python's to word, before any folder or lock file is made
    if journal.pending().is_err() {
        return Outcome::unported("a journal path Python refuses");
    }
    let step = match journal.locked(|| locked(req, &root, &journal, &rows, &group)) {
        Ok(step) => step,
        Err(error) if error.message == BUSY => refusal(BUSY),
        Err(_) => Step::Defer("a lock Python words itself"),
    };
    match step {
        Step::Defer(why) => Outcome::unported(why),
        Step::Stop {
            stdout,
            stderr,
            code,
        } => done(stdout, stderr, code),
        Step::Planned { plan, group } => {
            let mut stdout = plan.lines.join("\n") + "\n";
            if plan.applied > 0 {
                let _ = writeln!(stdout, "group\t{group}");
                usage::log_usage(
                    Some(&root),
                    &[
                        ("cmd", Json::Str("synthesis".to_owned())),
                        ("action", Json::Str("integrate".to_owned())),
                    ],
                    req.env,
                    &usage::utc_stamp(req.env),
                    req.cwd,
                );
            }
            done(stdout, String::new(), 0)
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{FileChange, Step, write};
    use crate::platform::file_journal::{FileJournal, SPLIT_VERSION};
    use std::cell::Cell;
    use std::path::Path;

    fn change(rel: &str, old: &str, new: &str) -> FileChange {
        FileChange {
            rel: rel.to_owned(),
            old: old.as_bytes().to_vec(),
            new: new.as_bytes().to_vec(),
        }
    }

    fn real(path: &Path, data: &[u8]) -> std::io::Result<()> {
        crate::platform::safe_io::replace_file(path, data, None)
    }

    fn setup() -> (tempfile::TempDir, FileJournal, Vec<FileChange>) {
        let dir = tempfile::tempdir().expect("a folder");
        let root = std::fs::canonicalize(dir.path()).expect("a real path");
        std::fs::write(root.join("a.md"), "a-old").expect("written");
        std::fs::write(root.join("b.md"), "b-old").expect("written");
        let journal = FileJournal::new(
            &root,
            crate::notes::recover::INTEGRATE_FOLDER,
            SPLIT_VERSION,
        )
        .expect("journal");
        let changes = vec![
            change("a.md", "a-old", "a-new"),
            change("b.md", "b-old", "b-new"),
        ];
        (dir, journal, changes)
    }

    #[test]
    fn the_files_and_the_log_are_written_and_the_journal_cleared() {
        let (dir, journal, changes) = setup();
        let root = std::fs::canonicalize(dir.path()).expect("a real path");
        let done =
            journal.locked(|| write(&root, &journal, &changes, (&"a".repeat(32), "T"), &real));
        assert!(matches!(done, Ok(Ok(()))));
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).expect("read"),
            "a-new"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.md")).expect("read"),
            "b-new"
        );
        let log = std::fs::read_to_string(root.join(".curation-log")).expect("log");
        assert_eq!(log.lines().count(), 2);
        assert!(log.contains("\"before\": \"a-old\""));
        assert!(!journal.pending().expect("chain"));
    }

    #[test]
    fn a_failed_replace_puts_every_file_back_and_clears_the_journal() {
        let (dir, journal, changes) = setup();
        let root = std::fs::canonicalize(dir.path()).expect("a real path");
        let calls = Cell::new(0);
        let failing = |path: &Path, data: &[u8]| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                return Err(std::io::Error::other("disk full"));
            }
            real(path, data)
        };
        let done = journal
            .locked(|| write(&root, &journal, &changes, (&"a".repeat(32), "T"), &failing))
            .expect("the lock");
        let Err(Step::Stop { stderr, code, .. }) = done else {
            panic!("the write should stop");
        };
        assert_eq!(code, 2);
        assert!(stderr.starts_with("mem: "), "{stderr}");
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).expect("read"),
            "a-old"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.md")).expect("read"),
            "b-old"
        );
        assert!(!root.join(".curation-log").exists());
        assert!(!journal.pending().expect("chain"));
    }

    #[test]
    fn a_file_changed_since_it_was_read_is_refused_before_anything_is_written() {
        let (dir, journal, changes) = setup();
        let root = std::fs::canonicalize(dir.path()).expect("a real path");
        std::fs::write(root.join("b.md"), "someone else").expect("written");
        let done = journal
            .locked(|| write(&root, &journal, &changes, (&"a".repeat(32), "T"), &real))
            .expect("the lock");
        let Err(Step::Stop { stderr, code, .. }) = done else {
            panic!("the write should stop");
        };
        assert_eq!(code, 2);
        assert_eq!(
            stderr,
            "mem: b.md changed since it was read, so nothing was written: run the command again\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("a.md")).expect("read"),
            "a-old"
        );
        assert!(!journal.pending().expect("chain"));
    }
}
