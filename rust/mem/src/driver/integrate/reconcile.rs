//! The settling of an apply a dead or failed run left (`_recover`, `_adopt`, `reconcile`): roll back a pending
//! integration journal, then, when the intent's group is in the curation log, record it and mark its notes done;
//! otherwise the notes stay eligible. `run` calls [`reconcile`] first; `mem` is reached through a function, so the
//! decision is tested without a process.
//!
//! Nothing is guessed: a journal or intent that cannot be read, a log Python reads and this port does not, or a
//! `mem --recover` that fails leaves the intent where it is and records the failure.

use crate::driver::Step;
use crate::driver::Stop;
use crate::driver::jobs::truncate_failure;
use crate::driver::mem_child::{Done, problem};
use crate::driver::run::append_log;
use mem_core::integrate::log::log_entries;
use mem_core::integrate::state::{
    GroupRecord, INTENT_FILE, Intent, RunRecord, delete_intent, mark_done, read_intent,
    write_record,
};
use mem_core::notes::INTEGRATE_FOLDER;
use mem_core::platform::file_journal::{FileJournal, SPLIT_VERSION};
use mem_core::py;
use std::path::{Path, PathBuf};

/// One run being settled: the store, its state folder, its record and the run's own folder for the log.
pub(super) struct Job<'a> {
    pub store: &'a Path,
    pub folder: PathBuf,
    pub root: PathBuf,
    pub record: RunRecord,
    /// A `mem` call: the arguments after `mem`, what it printed.
    pub mem: &'a dyn Fn(&[&str]) -> Step<Done>,
}

impl Job<'_> {
    pub(super) fn log(&self, text: &str) -> Step<()> {
        append_log(&self.root, text)
    }

    /// `Job.fail`: the failure in the record and the log.
    pub(super) fn fail(&mut self, text: &str) -> Step<()> {
        self.record.failures.push(text.to_owned());
        self.log(&format!("failure: {text}"))?;
        write_record(&self.folder, &self.record).map_err(Stop::from)
    }

    /// `_recover`: rolls back a pending integration journal; `false` (a failure recorded) when that failed.
    fn recover(&mut self) -> Step<bool> {
        let journal = FileJournal::new(
            &mem_core::files::resolve(self.store),
            INTEGRATE_FOLDER,
            SPLIT_VERSION,
        )?;
        if !journal.pending()? {
            return Ok(true);
        }
        let done = (self.mem)(&["synthesis", "integrate", "--recover"])?;
        self.log(&format!(
            "recover: exit {} {} {}",
            done.code,
            py::strip(&done.stdout),
            py::strip(&done.stderr)
        ))?;
        if done.code != 0 {
            let text = problem(&done, "mem synthesis integrate --recover");
            self.fail(&text)?;
            return Ok(false);
        }
        Ok(true)
    }

    /// `_adopt`: records a committed group the run did not see and marks its notes done.
    fn adopt(&mut self, intent: &Intent) -> Step<()> {
        if self
            .record
            .groups
            .iter()
            .all(|g| g.group_id != intent.group)
        {
            self.record.groups.push(GroupRecord {
                handles: vec![format!("s:{}", intent.synthesis)],
                group_id: intent.group.clone(),
                kind: "integrate".to_owned(),
                undone: false,
            });
            write_record(&self.folder, &self.record)?;
        }
        for (handle, digest) in &intent.notes {
            mark_done(&self.folder, handle, digest)?;
        }
        Ok(())
    }
}

/// `reconcile`: `false` (a failure recorded, the intent kept) when recovery failed or the intent is malformed.
///
/// # Errors
/// What Python lets out of the run as an exception (a file that cannot be written, a journal link).
pub(super) fn reconcile(job: &mut Job) -> Step<bool> {
    if !job.recover()? {
        return Ok(false);
    }
    let intent = match read_intent(&job.folder) {
        Ok(None) => return Ok(true),
        Ok(Some(intent)) => intent,
        Err(why) => {
            let path = job.folder.join(INTENT_FILE);
            job.fail(&truncate_failure(&format!(
                "unreadable intent file {}: {}",
                path.display(),
                why.0
            )))?;
            return Ok(false);
        }
    };
    let entries = match log_entries(job.store) {
        Ok(entries) => entries,
        Err(why) => {
            job.fail(&truncate_failure(&format!(
                "the curation log cannot be read ({why}); intent of group {} kept",
                intent.group
            )))?;
            return Ok(false);
        }
    };
    let committed = entries
        .iter()
        .any(|entry| entry.group.as_deref() == Some(intent.group.as_str()));
    if committed {
        job.adopt(&intent)?;
    }
    delete_intent(&job.folder)?;
    let state = if committed {
        "committed"
    } else {
        "not committed"
    };
    job.log(&format!("reconciled group {}: {state}", intent.group))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{Job, reconcile};
    use crate::driver::mem_child::Done;
    use mem_core::integrate::state::{
        INTENT_FILE, Intent, RunRecord, read_done, read_intent, write_intent,
    };
    use mem_core::notes::INTEGRATE_FOLDER;
    use mem_core::platform::file_journal::{FileJournal, SPLIT_VERSION};
    use std::cell::RefCell;
    use std::path::Path;

    struct World {
        store: tempfile::TempDir,
        state: tempfile::TempDir,
    }

    fn world() -> World {
        let (store, state) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::create_dir_all(state.path().join("run")).unwrap();
        World { store, state }
    }

    fn intent() -> Intent {
        Intent {
            group: "g1".into(),
            synthesis: "syn".into(),
            notes: vec![("n1".into(), "d1".into()), ("n2".into(), "d2".into())],
            run_id: "run".into(),
        }
    }

    fn answer(code: i32) -> Done {
        Done {
            code,
            stdout: String::new(),
            stderr: "boom".into(),
        }
    }

    /// Settles `world` with a `mem` that answers `code`; the job's record and the calls made.
    fn settle(world: &World, code: i32) -> (bool, RunRecord, Vec<String>) {
        let calls = RefCell::new(Vec::new());
        let mem = |args: &[&str]| {
            calls.borrow_mut().push(args.join(" "));
            Ok(answer(code))
        };
        let mut job = Job {
            store: world.store.path(),
            folder: world.state.path().to_owned(),
            root: world.state.path().join("run"),
            record: RunRecord::new("run", "t"),
            mem: &mem,
        };
        let ok = reconcile(&mut job).unwrap();
        (ok, job.record, calls.into_inner())
    }

    fn log(world: &World, text: &str) {
        std::fs::write(world.store.path().join(".curation-log"), text).unwrap();
    }

    fn pending_journal(store: &Path) {
        let journal = FileJournal::new(store, INTEGRATE_FOLDER, SPLIT_VERSION).unwrap();
        std::fs::create_dir_all(journal.journal_path().parent().unwrap()).unwrap();
        std::fs::write(journal.journal_path(), "{}").unwrap();
    }

    #[test]
    fn no_intent_and_no_journal_is_nothing_to_settle() {
        let world = world();
        let (ok, record, calls) = settle(&world, 0);
        assert!(ok && record.failures.is_empty() && calls.is_empty());
    }

    #[test]
    fn a_committed_group_is_recorded_and_its_notes_are_done() {
        let world = world();
        write_intent(world.state.path(), &intent()).unwrap();
        log(
            &world,
            "{\"handle\": \"s/syn.md\", \"group\": \"g1\", \"before\": \"x\"}\n",
        );
        let (ok, record, _) = settle(&world, 0);
        assert!(ok);
        assert_eq!(record.groups.len(), 1);
        assert_eq!(record.groups[0].handles, ["s:syn"]);
        let done = read_done(world.state.path()).unwrap();
        assert!(done.is_done("n1", "d1") && done.is_done("n2", "d2"));
        assert_eq!(read_intent(world.state.path()), Ok(None));
    }

    #[test]
    fn a_group_the_log_lacks_is_dropped_and_its_notes_stay_eligible() {
        let world = world();
        write_intent(world.state.path(), &intent()).unwrap();
        log(
            &world,
            "{\"handle\": \"a\", \"group\": \"other\", \"before\": \"x\"}\n",
        );
        let (ok, record, _) = settle(&world, 0);
        assert!(ok && record.groups.is_empty());
        assert!(read_done(world.state.path()).unwrap().is_empty());
        assert!(!world.state.path().join(INTENT_FILE).exists());
    }

    #[test]
    fn an_unreadable_intent_is_kept_and_recorded_as_a_failure() {
        let world = world();
        std::fs::write(world.state.path().join(INTENT_FILE), "{").unwrap();
        let (ok, record, _) = settle(&world, 0);
        assert!(!ok && record.failures[0].starts_with("unreadable intent file"));
        assert!(world.state.path().join(INTENT_FILE).exists());
    }

    #[test]
    fn a_log_that_cannot_be_read_keeps_the_intent() {
        let world = world();
        write_intent(world.state.path(), &intent()).unwrap();
        log(
            &world,
            "{\"action\": \"restore\", \"handle\": \"a\", \"undone\": true}\n",
        );
        let (ok, record, _) = settle(&world, 0);
        assert!(!ok && record.failures.len() == 1);
        assert!(world.state.path().join(INTENT_FILE).exists());
        assert!(read_done(world.state.path()).unwrap().is_empty());
    }

    #[test]
    fn a_pending_journal_is_rolled_back_first_and_a_failure_keeps_the_intent() {
        let world = world();
        pending_journal(world.store.path());
        write_intent(world.state.path(), &intent()).unwrap();
        let (ok, record, _) = settle(&world, 1);
        assert!(!ok);
        assert_eq!(
            record.failures,
            ["mem synthesis integrate --recover failed: boom"]
        );
        assert!(world.state.path().join(INTENT_FILE).exists());
        let (ok, record, calls) = settle(&world, 0);
        assert!(ok && calls == ["synthesis integrate --recover"] && record.failures.is_empty());
        assert!(!world.state.path().join(INTENT_FILE).exists());
    }

    #[test]
    fn a_log_that_is_no_utf8_keeps_the_intent_and_marks_nothing() {
        let world = world();
        write_intent(world.state.path(), &intent()).unwrap();
        std::fs::write(world.store.path().join(".curation-log"), b"\xff\xfe{}\n").unwrap();
        let (ok, record, _) = settle(&world, 0);
        assert!(!ok && record.failures.len() == 1);
        assert!(world.state.path().join(INTENT_FILE).exists());
        assert!(read_done(world.state.path()).unwrap().is_empty());
    }

    /// Python's `unlink(missing_ok=True)` raises for a file it cannot remove: the settling fails, it does not go on.
    #[cfg(unix)]
    #[test]
    fn an_intent_that_cannot_be_removed_fails_the_settling() {
        use std::os::unix::fs::PermissionsExt;
        let world = world();
        write_intent(world.state.path(), &intent()).unwrap();
        log(&world, "");
        let locked = std::fs::Permissions::from_mode(0o500);
        std::fs::set_permissions(world.state.path(), locked).unwrap();
        if std::fs::write(world.state.path().join("probe"), "").is_ok() {
            return; // running as root: the folder cannot be locked
        }
        let mem = |_: &[&str]| Ok(answer(0));
        let mut job = Job {
            store: world.store.path(),
            folder: world.state.path().to_owned(),
            root: world.state.path().join("run"),
            record: RunRecord::new("run", "t"),
            mem: &mem,
        };
        let outcome = reconcile(&mut job);
        std::fs::set_permissions(world.state.path(), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        assert!(outcome.is_err());
    }
}
