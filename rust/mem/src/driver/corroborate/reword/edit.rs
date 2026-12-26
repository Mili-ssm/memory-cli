//! The step's `mem memory edit` calls, journaled in a run folder of their own, made at the first edit.

use super::super::applier::{Applier, Setup};
use super::super::journal::{self, Journal, write_private};
use super::{Host, Tool};
use crate::driver::uninterrupted;
use crate::driver::{Step, jobs, os};
use mem_core::memories::Memory;
use mem_core::platform::files::private_dir;
use std::path::{Path, PathBuf};

/// `SETTLE_STATE`: beside the global records.
const SETTLE_STATE: &str = ".settle-state.json";
/// The variables an edit must not start a settling run with.
const SETTLE_VARS: [&str; 3] = ["MEM_SETTLE_AUTO", "MEM_SETTLE_MINUTES", "MEM_SETTLE_CLAUDE"];
/// Only exit 4 of `mem memory edit` (a secret, a forbidden term) refuses the text; exit 2 is also a usage error or
/// "not found", which says nothing about the text.
const REFUSED_EXIT: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Edit {
    Written,
    Refused,
    Failed,
}

pub(super) struct Editor<'a> {
    host: &'a Host<'a>,
    tool: &'a Tool,
    global: Option<&'a Path>,
    run: Option<(PathBuf, Journal)>,
}

/// `<stamp>-<pid>` of a run folder that does not exist yet.
fn run_folder(cdir: &Path) -> Step<PathBuf> {
    let base = format!("{}-{}", jobs::clock("%Y%m%d-%H%M%S")?, std::process::id());
    let runs = cdir.join("runs");
    let mut run = runs.join(format!("{base}-reword"));
    let mut n = 1;
    while run.exists() {
        n += 1;
        run = runs.join(format!("{base}-{n}-reword"));
    }
    Ok(run)
}

impl<'a> Editor<'a> {
    pub(super) fn new(host: &'a Host<'a>, tool: &'a Tool, global: Option<&'a Path>) -> Self {
        Self {
            host,
            tool,
            global,
            run: None,
        }
    }

    fn open(&mut self) -> Step<&mut (PathBuf, Journal)> {
        let opened = if let Some(opened) = self.run.take() {
            opened
        } else {
            let run = run_folder(self.host.cdir)?;
            private_dir(&run).map_err(os(&run))?;
            // marks the run: its undo leaves the pass's `seen.json` alone
            let marker = run.join("fill");
            write_private(&marker, b"").map_err(os(&marker))?;
            let journal = Journal::new(&run);
            (run, journal)
        };
        Ok(self.run.insert(opened))
    }

    /// `mem memory edit` of the record `m` with `flags`, its changed files journaled.
    pub(super) fn edit(
        &mut self,
        project: Option<&Path>,
        m: &Memory,
        flags: &[&str],
    ) -> Step<Edit> {
        let Some(path) = m.path.as_deref() else {
            return Ok(Edit::Failed);
        };
        let (tool, global) = (self.tool, self.global);
        let (run, journal) = self.open()?;
        let mut watched = vec![path.to_owned()];
        // an edit of a global record may update the settle state
        if project.is_none() {
            watched.extend(path.parent().map(|folder| folder.join(SETTLE_STATE)));
        }
        // one record that cannot be read is one failed edit: an error here would lose the state of a paid pass
        let before = match journal::watch(&watched) {
            Ok(before) => before,
            Err(error) => {
                jobs::append_log(run, &format!("not edited: {}", error.error().message))?;
                return Ok(Edit::Failed);
            }
        };
        let handle = format!("m:{}", m.handle);
        let mut args = vec!["memory", "edit", &handle];
        if project.is_none() {
            args.push("--global");
        }
        args.extend_from_slice(flags);
        let applier = Applier::new(Setup {
            journal: Journal::new(run),
            lessons: &[],
            global,
            cwd: run,
            mem: &tool.mem,
            env: &tool.env,
            log: &|_| {},
        });
        let done = applier.mem(&args, project, None, &SETTLE_VARS);
        journal.commit("reword", before)?;
        uninterrupted()?;
        Ok(match done.map(|done| done.code) {
            Some(0) => Edit::Written,
            Some(REFUSED_EXIT) => Edit::Refused,
            _ => Edit::Failed,
        })
    }
}
