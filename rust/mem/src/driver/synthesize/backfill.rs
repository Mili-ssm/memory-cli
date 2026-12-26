//! `mem-synthesize --backfill` (`backfill.py` `run_backfill`): inline references for existing syntheses, one
//! reference session each, the batch with its budget, its table and the done list that keeps what a session settled.

use super::cli::Args;
use super::pipeline::Context;
use super::references::{Entries, backfill_one, load_done, save_done, select_at};
use super::run::{Setup, complain, crashed, prune_old_runs, say};
use crate::driver::mem_child::history_commit;
use crate::driver::paths::make_dirs;
use crate::driver::start;
use crate::driver::{Step, jobs, os};
use mem_core::config::{self, Env};
use mem_core::files::{is_dir, is_file, resolve};
use mem_core::headless::NO_COST;
use mem_core::platform::interrupt;
use mem_core::py::PyError;
use mem_core::py::json::value::PyValue;
use mem_core::synthesize::backfill::{BackfillRow, backfill_row, backfill_table};
use mem_core::synthesize::done::Done;
use mem_core::synthesize::select::Selected;
use mem_core::synthesize::topics::ESTIMATE_PER_BACKFILL;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// The due syntheses: handle and its selected parts, in order.
type Due = Vec<(String, Vec<Selected>)>;

/// The syntheses of the folder, sorted by handle (`document.load`'s stems); a folder that cannot be read has none.
fn all_handles(folder: &Path) -> Vec<String> {
    if !is_dir(folder) {
        return Vec::new();
    }
    let Ok(listing) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = listing
        .filter_map(Result::ok)
        .filter(|entry| is_file(&entry.path()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter_map(|name| {
            name.strip_suffix(".md").map(|stem| {
                if stem.is_empty() {
                    name.clone()
                } else {
                    stem.to_owned()
                }
            })
        })
        .collect();
    names.sort();
    names
}

/// `_backfill_dry_run`.
fn dry_run(due: &Due, skipped: usize, budget: f64) {
    for (name, parts) in due {
        let each: Vec<String> = parts
            .iter()
            .map(|part| {
                format!(
                    "{} ({} of {} units without reference)",
                    part.handle,
                    part.bare.len(),
                    part.units.len()
                )
            })
            .collect();
        say(&format!("s:{name}: {}", each.join("; ")));
    }
    say(&format!(
        "mem-synthesize --backfill dry run: {} syntheses ({skipped} skipped); estimated cost {:.2} USD (budget {budget:.2})",
        due.len(),
        f64::from(u32::try_from(due.len()).unwrap_or(u32::MAX)) * ESTIMATE_PER_BACKFILL
    ));
}

/// `_backfill_root`: a new private folder in the state folder (`tempfile.mkdtemp`).
pub(super) fn make_root(state: &Path) -> Step<PathBuf> {
    make_dirs(state)?;
    prune_old_runs(state, jobs::now());
    let prefix = format!("backfill-{}-", jobs::clock("%Y%m%d-%H%M%S")?);
    let root = tempfile::Builder::new()
        .prefix(&prefix)
        .rand_bytes(8)
        .tempdir_in(state)
        .map(tempfile::TempDir::keep)
        .map_err(os(state))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // the sessions' transcripts are private (`mkdtemp` makes the folder 0700)
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).map_err(os(&root))?;
    }
    Ok(root)
}

/// The due syntheses of one run, one after the other, with the budget they share (`_BackfillBatch`).
struct Batch<'a> {
    ctx: &'a Context,
    root: &'a Path,
    store_key: &'a Path,
    budget: f64,
    /// Each synthesis's entries of the done list: what it held, then what the sessions settled.
    done: BTreeMap<String, Entries>,
    rows: Vec<BackfillRow>,
    spent: f64,
    unknown: bool,
}

impl Batch<'_> {
    fn run(&mut self, due: &Due) -> Step<()> {
        for (name, parts) in due {
            let row = if self.spent >= self.budget || self.unknown {
                let why = if self.unknown {
                    "an earlier session returned no cost"
                } else {
                    "budget"
                };
                backfill_row(name, parts.len(), 0, &format!("not started: {why}"))
            } else {
                self.one(name, parts)?
            };
            self.rows.push(row);
        }
        Ok(())
    }

    fn one(&mut self, name: &str, parts: &[Selected]) -> Step<BackfillRow> {
        self.ctx
            .log(&format!("{name}: start (spent {:.3})", self.spent))?;
        let mut entries = self.done.remove(name).unwrap_or_default();
        let mut row = backfill_one(
            self.ctx,
            (self.root, name),
            parts,
            self.budget - self.spent,
            &mut entries,
        )?;
        self.spent += row.cost;
        if !entries.is_empty()
            && let Err(error) = save_done(&self.ctx.done_file, self.store_key, name, &entries)
        {
            row.status = format!("ok, done list not saved: {}", error.error().message)
                .chars()
                .take(100)
                .collect();
        }
        self.done.insert(name.to_owned(), entries);
        self.unknown = row.status.contains(NO_COST);
        Ok(row)
    }
}

/// `_backfill_sessions`: the run folder, the commits around the batch, the table; the exit code.
fn sessions(
    make: impl FnOnce(&Path) -> Context,
    state: &Path,
    due: &Due,
    (store_key, budget, held): (&Path, f64, &Done),
) -> Step<i32> {
    let root = make_root(state)?;
    let ctx = make(&root);
    let label = due
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    say(&format!(
        "mem-synthesize --backfill: {} syntheses ({label}), budget {budget:.2} USD, log {}",
        due.len(),
        ctx.log.display()
    ));
    let settings = PyValue::Dict(vec![("disableAllHooks".to_owned(), PyValue::Bool(true))]);
    fs::write(&ctx.settings, jobs::dumps(&settings)).map_err(os(&ctx.settings))?;
    let log = |text: &str| ctx.log(text);
    history_commit(
        &ctx.mem(),
        &format!("mem-synthesize: before backfill {label}"),
        &log,
    )?;
    let key_text = store_key.to_string_lossy();
    let done = due
        .iter()
        .map(|(name, _)| {
            let held: Entries = held.of(&key_text, name).into_iter().collect();
            (name.clone(), held)
        })
        .collect();
    let mut batch = Batch {
        ctx: &ctx,
        root: &root,
        store_key,
        budget,
        done,
        rows: Vec::new(),
        spent: 0.0,
        unknown: false,
    };
    batch.run(due)?;
    history_commit(
        &ctx.mem(),
        &format!("mem-synthesize: after backfill {label}"),
        &log,
    )?;
    say(&backfill_table(&batch.rows));
    say(&format!(
        "total cost USD {:.3}; log {}",
        batch.spent,
        ctx.log.display()
    ));
    Ok(i32::from(batch.rows.iter().any(|row| row.status != "ok")))
}

/// The due syntheses of the call (`names` that have a part to send), and how many were skipped.
fn select_due(names: &[String], folder: &Path, held: &Done, key: &str) -> Step<(Due, usize)> {
    let mut due: Due = Vec::new();
    for name in names {
        let chosen = select_at(&folder.join(format!("{name}.md")), &held.of(key, name))?;
        if chosen.is_empty() {
            continue;
        }
        match due.iter_mut().find(|(each, _)| each == name) {
            Some(slot) => slot.1 = chosen,
            None => due.push((name.clone(), chosen)),
        }
    }
    let skipped = names.len() - due.len();
    Ok((due, skipped))
}

/// `run_backfill` for the arguments of a call and the store it names: the exit code.
pub(super) fn run(args: &Args, handles: &[String], store: &Path, env: &Env) -> i32 {
    let folder = store.join("syntheses");
    let names: Vec<String> = if handles.is_empty() {
        all_handles(&folder)
    } else {
        handles
            .iter()
            .map(|h| h.strip_prefix("s:").unwrap_or(h).to_owned())
            .collect()
    };
    let missing: Vec<&str> = names
        .iter()
        .filter(|name| !is_file(&folder.join(format!("{name}.md"))))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        complain(&format!(
            "mem-synthesize: no synthesis named {}",
            missing.join(", ")
        ));
        return 2;
    }
    let Some(state) = config::state_dir(env) else {
        return crashed(&PyError::new("RuntimeError", "no state folder"));
    };
    let done_file = state.join("backfill-done.json");
    let Some(held) = load_done(&done_file) else {
        complain(&format!(
            "mem-synthesize: {} is not a readable done list; move it away (the next run then treats every part as due)",
            done_file.display()
        ));
        return 1;
    };
    let key = resolve(store);
    let (due, skipped) = match select_due(&names, &folder, &held, &key.to_string_lossy()) {
        Ok(found) => found,
        Err(error) => return crashed(&error.error()),
    };
    if due.is_empty() {
        say(&format!(
            "mem-synthesize --backfill: nothing to do ({skipped} syntheses skipped: no due part)"
        ));
        return 0;
    }
    if args.dry_run {
        dry_run(&due, skipped, args.budget);
        return 0;
    }
    let Some(claude) = start::claude_of(args.claude.as_deref(), env) else {
        complain(&format!("mem-synthesize: {}", start::NO_CLAUDE));
        return 2;
    };
    let Some(setup) = Setup::of(env, store) else {
        return 2;
    };
    interrupt::install();
    let make = |root: &Path| setup.context(claude, store, env, (root, &done_file));
    sessions(make, &state, &due, (&key, args.budget, &held))
        .unwrap_or_else(|error| super::run::ended(&error))
}
