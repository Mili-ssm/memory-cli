//! Carries out the actions of a group through `mem` commands and journals what each changed (`run.py::Applier`).
//!
//! A refusal (exit 4 or 5 of `remember`, a non-zero `merge` other than busy) is counted and marks the group so it is
//! not tried again. Any other result of a `mem` call (an exit nobody documents, a timeout, no process) is a failure:
//! it stops the group, marks nothing, and the next run tries again. After an interrupt no `mem` call starts, and
//! what the last one changed is still journalled.

use super::journal::{self, Journal, Watched};
use crate::driver::Step;
use crate::driver::Stop;
use crate::driver::env::without_session_vars;
use crate::driver::mem_child::{self, Done};
use crate::driver::uninterrupted;
use mem_core::corroborate::{
    Action, ActionKind, Group, Lesson, REMEMBER_BODY, case_confirms, first_case, remember_args,
};
use mem_core::platform::write_lock::BUSY_EXIT;
use mem_core::py::{self, PyError};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The exit of `mem remember` and `mem confirm` for a claim or a case that is already there.
const ALREADY_THERE: i32 = 3;
/// The exits of `mem remember` that refuse the record.
const REFUSED_REMEMBER: [i32; 2] = [4, 5];
/// A `remember` row that says what happened: the handle, then "sighting" or the like.
const ROW_FIELDS: usize = 2;
const MEM_TIMEOUT: Duration = Duration::from_secs(60);

/// What happened, as the run reports it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub written: u64,
    pub sightings: u64,
    pub links: u64,
    pub merges: u64,
    pub refused: u64,
    pub failed_actions: u64,
    pub cases: u64,
}

impl Counts {
    /// The counts by the names Python's dictionary gives them, in its order.
    #[must_use]
    pub fn entries(&self) -> [(&'static str, u64); 7] {
        [
            ("written", self.written),
            ("sightings", self.sightings),
            ("links", self.links),
            ("merges", self.merges),
            ("refused", self.refused),
            ("failed_actions", self.failed_actions),
            ("cases", self.cases),
        ]
    }
}

/// What an [`Applier`] works on.
pub struct Setup<'a> {
    pub journal: Journal,
    pub lessons: &'a [Lesson],
    /// The folder of the global memories.
    pub global: Option<&'a Path>,
    /// The working folder of the `mem` calls.
    pub cwd: &'a Path,
    /// The `mem` binary.
    pub mem: &'a Path,
    /// The environment of the `mem` calls; the session's variables and `MEM_PROJECT` are dropped from it.
    pub env: &'a HashMap<String, String>,
    pub log: &'a dyn Fn(&str),
}

pub struct Applier<'a> {
    setup: Setup<'a>,
    pub counts: Counts,
    /// The lessons of the groups a command refused.
    pub refused_ids: BTreeSet<String>,
    /// The global record that this group's `write_global` made or found.
    written: Option<String>,
}

/// The tab-separated fields of the first line `mem` printed (a handle, then what happened).
fn first_row(done: &Done) -> Vec<String> {
    py::splitlines(py::strip(&done.stdout))
        .first()
        .map(|line| line.split('\t').map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The first `count` characters of `text` without the space around it, quoted.
fn quoted(text: &str, count: usize) -> String {
    py::repr(&py::strip(text).chars().take(count).collect::<String>())
}

fn done_or_there(done: &Done) -> bool {
    done.code == 0 || done.code == ALREADY_THERE
}

impl<'a> Applier<'a> {
    #[must_use]
    pub fn new(setup: Setup<'a>) -> Self {
        Self {
            setup,
            counts: Counts::default(),
            refused_ids: BTreeSet::new(),
            written: None,
        }
    }

    /// `mem ARGS` with `project` as `MEM_PROJECT` and without the variables `drop_env`; `None` when it did not run
    /// to its end, or did not start because of an interrupt.
    pub(crate) fn mem(
        &self,
        args: &[&str],
        project: Option<&Path>,
        stdin: Option<&str>,
        drop_env: &[&str],
    ) -> Option<Done> {
        let mut env = self.setup.env.clone();
        without_session_vars(&mut env);
        env.retain(|name, _| name != "MEM_PROJECT" && !drop_env.contains(&name.as_str()));
        if let Some(project) = project {
            env.insert(
                "MEM_PROJECT".to_owned(),
                project.to_string_lossy().into_owned(),
            );
        }
        let log = self.setup.log;
        let exe = self.setup.mem.to_string_lossy().into_owned();
        let cmd: Vec<String> = std::iter::once(exe)
            .chain(args.iter().map(|each| (*each).to_owned()))
            .collect();
        let child = mem_child::Child {
            cmd: &cmd,
            cwd: self.setup.cwd,
            env: &env,
            input: stdin,
        };
        let limits = mem_child::Limits::within(MEM_TIMEOUT);
        let done = match mem_child::run(&child, &limits, log, std::thread::sleep) {
            Ok(done) => Some(done),
            Err(mem_child::NotRun::Interrupted) => None,
            Err(mem_child::NotRun::Failed(kind, _)) => {
                log(&format!("mem could not run ({kind})"));
                None
            }
        };
        if let Some(done) = &done {
            log(&format!(
                "mem {}: exit {} {} {}",
                args.first().copied().unwrap_or_default(),
                done.code,
                quoted(&done.stdout, 120),
                quoted(&done.stderr, 200)
            ));
        }
        done
    }

    fn lesson(&self, id: Option<&str>) -> Step<&'a Lesson> {
        let id = id.unwrap_or_default();
        self.setup
            .lessons
            .iter()
            .find(|lesson| lesson.id == id)
            .ok_or_else(|| PyError::new("KeyError", py::repr(id)))
            .map_err(Stop::from)
    }

    fn handle(&self, id: Option<&str>) -> Step<String> {
        Ok(format!("m:{}", self.lesson(id)?.memory.handle))
    }

    fn path(&self, id: Option<&str>) -> Step<PathBuf> {
        let memory = &self.lesson(id)?.memory;
        memory
            .path
            .clone()
            .ok_or_else(|| PyError::new("AttributeError", "a lesson with no file"))
            .map_err(Stop::from)
    }

    /// Journals what `action` changed, then ends the run if an interrupt came meanwhile.
    fn commit(&mut self, action: &str, before: Watched) -> Step<()> {
        self.setup.journal.commit(action, before)?;
        uninterrupted()
    }

    /// The record that `a` names, or the one this group wrote.
    fn target(&self, a: &Action) -> Option<String> {
        a.target
            .as_deref()
            .filter(|t| !t.is_empty())
            .map(|t| format!("m:{t}"))
            .or_else(|| self.written.clone())
    }

    /// One `mem confirm` per case of the action, for the session's entry; exit 3 (the case is already there) is
    /// fine, exit 0 counts a case written. False when a call failed.
    fn add_cases(&mut self, target: &str, entries: &[String], cases: &[String]) -> bool {
        for case in case_confirms(entries, cases) {
            let done = self.mem(
                &[
                    "confirm",
                    target,
                    "--global",
                    &format!("--source={}", case.entry),
                    &format!("--outcome={}", case.outcome),
                    &format!("--seen-on={}", case.seen_on),
                ],
                None,
                None,
                &[],
            );
            let Some(done) = done.filter(done_or_there) else {
                return false;
            };
            self.counts.cases += u64::from(done.code == 0);
        }
        true
    }

    /// The sighting of `entry`: its first case rides on the first call, so no `seen` entry is logged for it. The
    /// result of that call, and whether the cases after it went well (`None` when the call itself did not work).
    fn sight(
        &mut self,
        target: &str,
        entry: &str,
        cases: &[String],
    ) -> (Option<Done>, Option<bool>) {
        let first = first_case(cases);
        let source = format!("--source={entry}");
        let mut args = vec![
            "confirm".to_owned(),
            target.to_owned(),
            "--global".to_owned(),
            source,
        ];
        if let Some((outcome, on)) = &first {
            args.extend([format!("--outcome={outcome}"), format!("--seen-on={on}")]);
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let done = self.mem(&args, None, None, &[]);
        let Some(code) = done.as_ref().filter(|d| done_or_there(d)).map(|d| d.code) else {
            return (done, None);
        };
        if first.is_some() && code == 0 {
            self.counts.cases += 1;
        }
        let rest = if first.is_some() {
            cases.get(1..).unwrap_or_default()
        } else {
            cases
        };
        let ok = self.add_cases(target, &[entry.to_owned()], rest);
        (done, Some(ok))
    }

    /// Every action of one group, in order; false when one was refused or failed and the rest was left.
    ///
    /// # Errors
    /// `KeyboardInterrupt`; an action that names no lesson; a journal that cannot be written.
    pub fn apply(&mut self, group: &Group, actions: &[Action]) -> Step<bool> {
        self.written = None;
        for a in actions {
            uninterrupted()?;
            let went = match a.kind {
                ActionKind::Merge | ActionKind::MergeGlobal => self.merge(group, a)?,
                ActionKind::WriteGlobal => self.write_global(group, a)?,
                ActionKind::Sighting => self.sighting(group, a)?,
                ActionKind::Cases => self.cases(group, a)?,
                ActionKind::Link => self.link(group, a)?,
            };
            if !went {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn merge(&mut self, group: &Group, a: &Action) -> Step<bool> {
        let (keep, gone) = (
            self.handle(a.keep.as_deref())?,
            self.handle(a.drop.as_deref())?,
        );
        let mut args = vec!["merge"];
        if a.kind == ActionKind::MergeGlobal {
            args.push("--global");
        }
        args.extend([keep.as_str(), gone.as_str()]);
        let paths = [self.path(a.keep.as_deref())?, self.path(a.drop.as_deref())?];
        let before = journal::watch(&paths)?;
        let done = self.mem(
            &args,
            a.project.as_ref().map(|p| p.path.as_path()),
            None,
            &[],
        );
        self.commit(a.kind.name(), before)?;
        Ok(match done {
            // busy is not a refusal: the next run tries the group again
            None => self.fail(),
            Some(done) if done.code == BUSY_EXIT => self.fail(),
            // left for curation, never forced
            Some(done) if done.code != 0 => self.refuse(group),
            Some(_) => {
                self.counts.merges += 1;
                true
            }
        })
    }

    fn write_global(&mut self, group: &Group, a: &Action) -> Step<bool> {
        let before = self
            .setup
            .global
            .map_or_else(|| journal::watch(&[]), journal::watch_folder)?;
        let args = remember_args(a);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        // no counts in the body: the record is not rewritten when a sighting arrives, so a figure would go stale
        let done = self.mem(&args, None, Some(REMEMBER_BODY), &[]);
        let first = done.as_ref().map(first_row).unwrap_or_default();
        let named = first.first().filter(|h| h.starts_with("m:")).cloned();
        let cases_ok = match (&done, &named) {
            (Some(done), Some(handle)) if done_or_there(done) => {
                self.add_cases(handle, &a.entries, &a.cases)
            }
            _ => true,
        };
        self.commit("write_global", before)?;
        if done.as_ref().is_some_and(|d| d.code == 0) && named.is_some() {
            self.counts.written += 1; // the record exists, though a case call may have failed
            self.written.clone_from(&named);
        }
        let Some(done) = done.filter(|_| cases_ok) else {
            return Ok(self.fail());
        };
        if done.code == ALREADY_THERE && first.len() == ROW_FIELDS && named.is_some() {
            self.written = named; // the claim exists: its sightings were added by `remember`
            self.counts.sightings += u64::from(first[1] == "sighting");
            return Ok(true);
        }
        Ok(if done.code == 0 && named.is_some() {
            true
        } else if REFUSED_REMEMBER.contains(&done.code) {
            self.refuse(group)
        } else {
            self.fail()
        })
    }

    /// The file of the global record `handle`.
    fn record_of(folder: &Path, handle: &str) -> PathBuf {
        folder.join(format!("{handle}.md"))
    }

    fn sighting(&mut self, group: &Group, a: &Action) -> Step<bool> {
        let (Some(target), Some(folder)) = (self.target(a), self.setup.global) else {
            return Ok(self.refuse(group));
        };
        let handle = target.get(2..).unwrap_or_default();
        let before = journal::watch(&[Self::record_of(folder, handle)])?;
        let entry = a.entry.as_deref().unwrap_or_default();
        let (done, cases_ok) = self.sight(&target, entry, &a.cases);
        self.commit("sighting", before)?;
        if done.as_ref().is_some_and(|d| d.code == 0) {
            self.counts.sightings += 1;
        }
        let failed = cases_ok == Some(false) || !done.is_some_and(|d| done_or_there(&d));
        Ok(!failed || self.fail())
    }

    fn cases(&mut self, group: &Group, a: &Action) -> Step<bool> {
        let (Some(target), Some(folder)) = (
            a.target.as_deref().filter(|t| !t.is_empty()),
            self.setup.global,
        ) else {
            return Ok(self.refuse(group));
        };
        let before = journal::watch(&[Self::record_of(folder, target)])?;
        let entries = [a.entry.clone().unwrap_or_default()];
        let ok = self.add_cases(&format!("m:{target}"), &entries, &a.cases);
        self.commit("cases", before)?;
        Ok(ok || self.fail())
    }

    fn link(&mut self, group: &Group, a: &Action) -> Step<bool> {
        let Some(target) = self.target(a) else {
            return Ok(self.refuse(group));
        };
        let member = a.member.as_deref();
        let before = journal::watch(&[self.path(member)?])?;
        let handle = self.handle(member)?;
        let done = self.mem(
            &["promote", "--done", &handle, "--to", &target],
            a.project.as_ref().map(|p| p.path.as_path()),
            None,
            &[],
        );
        self.commit("link", before)?;
        if done.is_some_and(|d| d.code == 0) {
            self.counts.links += 1;
            return Ok(true);
        }
        Ok(self.fail())
    }

    fn refuse(&mut self, group: &Group) -> bool {
        self.counts.refused += 1;
        self.refused_ids.extend(group.ids.iter().cloned());
        false
    }

    pub(super) fn fail(&mut self) -> bool {
        self.counts.failed_actions += 1;
        false
    }
}
