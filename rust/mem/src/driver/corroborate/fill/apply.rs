//! `apply_fill`: the items written into the records one at a time through `mem memory edit`, journaled in a run
//! folder. The caller holds the run lock.

use super::super::applier::{Applier, Setup};
use super::super::ask::interrupted;
use super::super::journal::{self, Journal};
use super::super::world::World;
use super::{Host, Tool, write_private};
use crate::driver::{Step, jobs, os};
use mem_core::config;
use mem_core::corroborate::{
    FillItem, Known, claim_unchanged, fill_records, item_refusal, load_flag, parse_item,
    scope_name, user_wrote_short,
};
use mem_core::memories::{Memory, Scope, load_memories};
use mem_core::platform::files::private_dir;
use mem_core::py::PyError;
use mem_core::py::json::value::PyValue;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// `SETTLE_STATE`: beside the global records.
const SETTLE_STATE: &str = ".settle-state.json";
/// The variables an edit must not start a settling run with.
pub(super) const SETTLE_VARS: [&str; 3] =
    ["MEM_SETTLE_AUTO", "MEM_SETTLE_MINUTES", "MEM_SETTLE_CLAUDE"];

/// What the apply did: `applied` holds the id of each item written and `refused` the id of each one `mem memory
/// edit` refused.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub written: usize,
    pub dropped: usize,
    pub failed: usize,
    pub applied: Vec<String>,
    pub refused: Vec<String>,
}

/// A record an id names.
struct Record {
    project: Option<PathBuf>,
    memory: Memory,
    scope: String,
}

/// The records by id, read now.
fn records(
    host: &Host<'_>,
    today: &str,
) -> Result<(HashMap<String, Record>, Option<PathBuf>), PyError> {
    let world = World::read(host.env, host.sandboxed(), today)?;
    let (found, global) = (world.project_memories(), world.global_memories());
    let known = fill_records(&found, &global)
        .into_iter()
        .map(|record| {
            let project = record.project.map(|p| p.path.clone());
            let scope = scope_name(project.as_deref(), &world.names);
            let one = Record {
                memory: record.memory.clone(),
                project,
                scope,
            };
            (record.id, one)
        })
        .collect();
    Ok((known, world.global))
}

/// The record as its file holds it now.
fn now_held(memory: &Memory, project: bool) -> Option<Memory> {
    let scope = if project {
        Scope::Project
    } else {
        Scope::Global
    };
    load_memories(memory.path.as_deref()?.parent()?, scope)
        .into_iter()
        .find(|one| one.handle == memory.handle)
}

struct Filler<'a, 'b> {
    applier: Applier<'a>,
    journal: Journal,
    known: &'b HashMap<String, Record>,
    used: HashSet<String>,
    today: String,
    user_read: bool,
    run: &'b Path,
    out: Applied,
}

impl Filler<'_, '_> {
    fn log(&self, text: &str) -> Step<()> {
        jobs::append_log(self.run, text)
    }

    /// `mem memory edit` of the record, its changed files journaled. True when it wrote.
    fn edit(&mut self, item: &FillItem, record: &Record) -> Step<bool> {
        let m = &record.memory;
        let Some(path) = m.path.clone() else {
            return Ok(false);
        };
        let mut watched = vec![path.clone()];
        // an edit of a global record may update the settle state
        if record.project.is_none() {
            watched.extend(path.parent().map(|folder| folder.join(SETTLE_STATE)));
        }
        let before = match journal::watch(&watched) {
            Ok(before) => before,
            Err(error) => {
                self.log(&format!("not edited: {}", error.message))?;
                return Ok(false);
            }
        };
        let handle = format!("m:{}", m.handle);
        let short = format!("--short={}", item.short.as_deref().unwrap_or_default());
        let topic = format!("--topic={}", item.topic.as_deref().unwrap_or_default());
        let mut args = vec!["memory", "edit", &handle];
        if record.project.is_none() {
            args.push("--global");
        }
        args.push(&short);
        if self.user_read {
            args.push("--user-read");
        }
        args.push(&topic);
        args.extend(load_flag(item.load.as_ref()));
        let done = self
            .applier
            .mem(&args, record.project.as_deref(), None, &SETTLE_VARS);
        self.journal.commit("fill", before)?;
        interrupted()?;
        Ok(done.is_some_and(|d| d.code == 0))
    }

    fn step(&mut self, n: usize, raw: &PyValue) -> Step<()> {
        let Some(item) = parse_item(raw, self.user_read) else {
            self.out.dropped += 1;
            return self.log(&format!(
                "item {n} dropped: not an object with id, short and topic"
            ));
        };
        let record = self.known.get(&item.id);
        let known = record.map(|r| Known {
            project: r.project.as_deref(),
            memory: &r.memory,
            scope: r.scope.clone(),
        });
        let used = self.used.contains(&item.id);
        let why = item_refusal(&item, known.as_ref(), used, &self.today);
        let (Some(record), None) = (record, &why) else {
            self.out.dropped += 1;
            return self.log(&format!("item {n} dropped: {}", why.unwrap_or_default()));
        };
        self.used.insert(item.id.clone());
        // the record as it is at the moment of the edit: the owner may have changed it since it was read
        let fresh = now_held(&record.memory, record.project.is_some());
        let Some(memory) = fresh.filter(|memory| claim_unchanged(&item, memory)) else {
            self.out.failed += 1;
            return self.log(&format!(
                "item {n} failed: {} changed its claim since the file was made",
                item.id
            ));
        };
        if !self.user_read && user_wrote_short(&memory) {
            self.out.dropped += 1;
            return self.log(&format!(
                "item {n} dropped: {} got a short form from its owner",
                item.id
            ));
        }
        if self.edit(&item, record)? {
            self.out.written += 1;
            self.out.applied.push(item.id);
            return Ok(());
        }
        self.out.failed += 1;
        self.log(&format!(
            "item {n} failed: mem refused or could not run for {}",
            item.id
        ))?;
        self.out.refused.push(item.id);
        Ok(())
    }
}

/// Writes `items` into the records and journals them in `run`. Without `user_read` (the automatic fill) an item
/// never sets `load`, and a short form the owner wrote meanwhile stays.
///
/// # Errors
/// `KeyboardInterrupt`; an unreadable registry; a run folder or journal that cannot be written.
pub fn apply_fill(
    host: &Host<'_>,
    tool: &Tool,
    items: &[PyValue],
    run: &Path,
    user_read: bool,
) -> Result<Applied, PyError> {
    let today = config::today(host.env);
    let (known, global) = records(host, &today)?;
    private_dir(run).map_err(os(run))?;
    // marks the run: its undo leaves the pass's `seen.json` alone
    let marker = run.join("fill");
    write_private(&marker, b"").map_err(os(&marker))?;
    let log = |text: &str| {
        // a log line that cannot be written shows again at the next one the run itself writes
        let _ = jobs::append_log(run, text);
    };
    let applier = Applier::new(Setup {
        journal: Journal::new(run),
        lessons: &[],
        global: global.as_deref(),
        cwd: run,
        mem: &tool.mem,
        env: &tool.env,
        log: &log,
    });
    let mut filler = Filler {
        applier,
        journal: Journal::new(run),
        known: &known,
        used: HashSet::new(),
        today,
        user_read,
        run,
        out: Applied::default(),
    };
    for (n, raw) in items.iter().enumerate() {
        interrupted()?;
        filler.step(n + 1, raw)?;
    }
    Ok(filler.out)
}
