//! `fill --dry-run --out FILE`: one writer session, its proposals in a file the owner reads; no record changes.

use super::super::ask::{Answer, PROPOSE_MODEL, interrupted, missing_codex, read_value, run_on};
use super::super::ask_file::filled;
use super::super::briefs::FILL_BRIEF;
use super::super::world::World;
use super::{
    Args, DEFAULT_BUDGET, Host, NAME, claude_of, complain, expanded, say, stopped, write_private,
};
use crate::driver::{Step, os};
use mem_core::config;
use mem_core::corroborate::{
    DryItem, FILL_CAP, Filled, Item, SessionLimits, Spend, dry_items, dry_text, fill_candidates,
    fill_lines, fill_records, scope_name, session_spec, validate_fill,
};
use mem_core::files::resolve;
use mem_core::platform::files::{can_write, mkdir_private};
use mem_core::py::json::value::PyValue;
use mem_core::runner::{self, Runner};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// `resolve_runner`: the pinned flag, `MEM_RUNNER`, the `runner` config file, the plugin's option.
pub(super) fn runner_of(host: &Host<'_>) -> Result<Runner, mem_core::py::PyError> {
    let line = config::config_line(host.env, "runner");
    let var = |name: &str| host.process.get(name).map_or("", String::as_str);
    runner::resolve(&[
        ("MEM_RUNNER", var("MEM_RUNNER")),
        (
            "the runner config file",
            line.as_deref().unwrap_or_default(),
        ),
        ("MEM_RUNNER_OPTION", var("MEM_RUNNER_OPTION")),
    ])
}

/// The folder of `out`, when it can be written and is in no repository; else why not.
fn out_refusal(out: &Path) -> Option<String> {
    let resolved = resolve(out);
    let folder = resolved.parent().unwrap_or(&resolved);
    if !(folder.is_dir() && can_write(folder)) {
        return Some(format!(
            "--out: {} is not a folder that can be written",
            folder.display()
        ));
    }
    folder
        .ancestors()
        .find(|above| above.join(".git").symlink_metadata().is_ok())
        .map(|repo| {
            format!(
                "--out is inside a repository ({}); the result holds memory text",
                repo.display()
            )
        })
}

/// What the writer's session gave: the proposals, the reasons for the dropped ones and the cost.
struct Proposed {
    kept: Vec<Filled>,
    reasons: Vec<String>,
    cost: f64,
}

/// One writer session in its scratch folder; `None` after its failure was told.
fn propose(
    host: &Host<'_>,
    claude: &str,
    budget: f64,
    candidates: &[Item<'_>],
    spend: &mut Spend,
) -> Step<Option<Proposed>> {
    let temp = tempfile::Builder::new()
        .prefix("mem-corroborate-fill-")
        .tempdir()
        .map_err(os(Path::new("mem-corroborate-fill-")))?;
    let scratch = temp.path();
    let settings = scratch.join("settings.json");
    write_private(&settings, br#"{"disableAllHooks": true}"#).map_err(os(&settings))?;
    let work = scratch.join("fill");
    mkdir_private(&work, false).map_err(os(&work))?;
    let lessons = work.join("lessons.txt");
    write_private(&lessons, fill_lines(candidates).as_bytes()).map_err(os(&lessons))?;
    let out = work.join("fill.json");
    let brief = filled(FILL_BRIEF, &[("lessons", &lessons), ("out", &out)])?;
    let limits = SessionLimits {
        model: PROPOSE_MODEL,
        max_budget: budget,
    };
    let spec = session_spec(claude, &work, &brief, &settings, limits);
    let done: Answer = run_on(spend, host.process, &work, &spec, Some(&out))?;
    if !done.has_result || done.error {
        complain(
            1,
            &format!("the session failed{}; nothing was written", done.because),
        );
        return Ok(None);
    }
    let ids: Vec<&str> = candidates.iter().map(|(id, _)| id.as_str()).collect();
    let answer = read_value(&out).unwrap_or(PyValue::Null);
    let (kept, reasons) = validate_fill(&answer, &ids);
    Ok(Some(Proposed {
        kept,
        reasons,
        cost: done.cost,
    }))
}

pub(super) fn run(host: &Host<'_>, args: &Args, out: &OsString) -> i32 {
    let mut spend = match runner_of(host) {
        Ok(runner) => Spend::new(runner),
        Err(error) => return complain(2, &error.message),
    };
    let claude = claude_of(args.claude.as_deref(), host.env);
    if spend.runner == Runner::Claude && claude.is_none() {
        return complain(
            1,
            "no claude binary (--claude, CLAUDE_CODE_EXECPATH or PATH)",
        );
    }
    if let Some(missing) = missing_codex(&spend, host.process) {
        return complain(1, missing);
    }
    let target: PathBuf = expanded(out, host.env);
    if let Some(why) = out_refusal(&target) {
        return complain(2, &why);
    }
    asked(
        host,
        args,
        claude.as_deref().unwrap_or_default(),
        &target,
        out,
        &mut spend,
    )
    .unwrap_or_else(|error| stopped("fill failed", &error))
}

fn asked(
    host: &Host<'_>,
    args: &Args,
    claude: &str,
    target: &Path,
    given: &OsString,
    spend: &mut Spend,
) -> Step<i32> {
    let today = config::today(host.env);
    let world = match World::read(host.env, host.sandboxed(), &today) {
        Ok(world) => world,
        Err(error) => {
            return Ok(complain(
                1,
                &format!("registry unreadable: {}", error.message),
            ));
        }
    };
    let (found, global) = (world.project_memories(), world.global_memories());
    let candidates = fill_candidates(&found, &global, &today, FILL_CAP, None)
        .map_err(|error| mem_core::py::PyError::new("ValueError", error.0))?;
    let scopes: HashMap<String, String> = fill_records(&found, &global)
        .into_iter()
        .map(|record| {
            let project = record.project.map(|p| p.path.as_path());
            (record.id, scope_name(project, &world.names))
        })
        .collect();
    let proposed = if candidates.is_empty() {
        Proposed {
            kept: Vec::new(),
            reasons: Vec::new(),
            cost: 0.0,
        }
    } else {
        let budget = args.budget.unwrap_or(DEFAULT_BUDGET);
        match propose(host, claude, budget, &candidates, spend)? {
            Some(proposed) => proposed,
            None => return Ok(1),
        }
    };
    interrupted()?;
    let items: Vec<DryItem> = dry_items(&candidates, proposed.kept, |id| {
        scopes.get(id).cloned().unwrap_or_default()
    });
    write_private(target, dry_text(&items).as_bytes()).map_err(os(target))?;
    let to_edit = items.iter().filter(|item| item.problem.is_some()).count();
    let price = if spend.runner == Runner::Codex {
        format!("{} tokens (codex)", spend.tokens)
    } else {
        format!("cost {:.3} USD", proposed.cost)
    };
    let shown = given.to_string_lossy();
    say(&format!(
        "{NAME}: fill: {} lessons asked, {} kept, {to_edit} to edit, {} dropped, {price}; read {shown}, edit or cut \
         it, then run fill --items {shown}",
        candidates.len(),
        items.len() - to_edit,
        proposed.reasons.len()
    ));
    for why in &proposed.reasons {
        mem_core::platform::text_mode::write_stderr(&format!("  not kept: {why}\n"));
    }
    Ok(0)
}
