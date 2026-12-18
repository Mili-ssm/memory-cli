//! `mem-research` (`entry/research.py`, `research/pipeline.py`): answer a question from memory, then (by depth) check
//! notes and the question against the web. One model session per step, one spend ledger for the whole run, every
//! step's input and output kept in the run folder.
//!
//! Served so far, the first half: the whole command line, `--dry-run` for every depth (the question check included),
//! the run folder, and `--depth memory` from start to report. Not served yet, each ended with a message and exit 2
//! before anything is written: the depths `contrast` and `deep` (the web, check and verdict steps, and `--contrast`
//! and `--allow-host`, which are read and kept for them) and `--self-check`.
//!
//! A model's answer, its files and its report are untrusted: an odd one gives what Python gives (a stop, a failed
//! run), never a panic, and what a model or `mem` wrote is shown with its control characters escaped.

mod cli;
mod dry_run;
mod memory;
mod report;
mod run;
mod text;

use crate::driver::{EXIT_USAGE, env, refuse};
use crate::protocol::{self, Preflight};
use cli::{Args, Parsed};
use mem_core::config::{Env, STORE_MARKER};
use mem_core::files::is_file;
use mem_core::platform::interrupt;
use mem_core::py;
use run::{Context, Plan};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const NAME: &str = "mem-research";

/// `LIMITS` and `PAGES` of one depth.
pub(super) struct Limits {
    /// USD of a run without `--budget`.
    budget: f64,
    /// Seconds for the whole run; under the 10 minutes a shell call of an agent may last.
    seconds: f64,
    /// Web pages read.
    pages: u32,
}

fn limits(depth: &str) -> Limits {
    let (budget, seconds, pages) = match depth {
        "memory" => (0.25, 180.0, 0),
        "deep" => (2.0, 540.0, 15),
        _ => (0.5, 300.0, 5),
    };
    Limits {
        budget,
        seconds,
        pages,
    }
}

/// `jobs.budget_of`: a finite number above 0, else the default.
fn budget_of(given: Option<&str>, default: f64) -> f64 {
    given
        .and_then(py::float)
        .filter(|number| number.is_finite() && *number > 0.0)
        .unwrap_or(default)
}

/// `mem_env`: the environment of the `mem` calls: aimed at `store`, a configured memories folder kept, no other
/// project's memories, and no plugin folder of an installed plugin on `PATH`.
fn mem_env(vars: &HashMap<String, String>, store: &Path) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = vars
        .iter()
        .filter(|(name, _)| {
            !matches!(name.as_str(), "MEM_STORE" | "MEM_PROJECT")
                && !name.starts_with("CLAUDE_PLUGIN_OPTION_")
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let separator = if cfg!(windows) { ';' } else { ':' };
    let path = env
        .get("PATH")
        .map(String::as_str)
        .unwrap_or_default()
        .split(separator)
        .filter(|folder| !folder.replace('\\', "/").contains("/plugins/cache/"))
        .collect::<Vec<_>>()
        .join(&separator.to_string());
    env.insert("PATH".to_owned(), path);
    env.insert("MEM_STORE".to_owned(), store.to_string_lossy().into_owned());
    env
}

/// `entry/research.py::main` for the argv `args`: the exit code.
#[must_use]
pub fn answer(args: &[OsString], env: &Env) -> i32 {
    match protocol::preflight(env) {
        Preflight::Go => {}
        Preflight::Refused(refusal) => return refusal.print(),
        Preflight::Defer(_) => {
            return refuse(
                NAME,
                "an environment variable is not text this build can read",
            );
        }
    }
    let args = match cli::parse(args, env) {
        Parsed::Run(args) => args,
        Parsed::Exit(code) => return code,
    };
    if let Some(code) = crate::driver::codex::refuse_codex(NAME, args.runner.as_deref(), env) {
        return code;
    }
    if args
        .question
        .as_deref()
        .is_none_or(|question| py::strip(question).is_empty())
    {
        return refuse(NAME, "error: a question is required");
    }
    let Some(store) = store_of(&args, env) else {
        return EXIT_USAGE;
    };
    let limits = limits(&args.depth);
    let budget = budget_of(args.budget.as_deref(), limits.budget);
    if args.dry_run {
        return dry_run::show(&args, &limits, budget, &store, env);
    }
    if args.depth != "memory" {
        return refuse(
            NAME,
            &format!(
                "--depth {} is not served by this build yet: use --depth memory (nothing was written)",
                args.depth
            ),
        );
    }
    research(&args, &store, budget, limits.seconds, env)
}

/// The store the run is about, when it is one; else the message is printed and `None` returned.
fn store_of(args: &Args, env: &Env) -> Option<PathBuf> {
    let found = env::resolve_store(args.store.as_deref(), env);
    match found {
        Some(store) if is_file(&store.join(STORE_MARKER)) => Some(store),
        other => {
            let shown = other.map_or_else(|| "None".to_owned(), |path| path.display().to_string());
            refuse(NAME, &format!("no store at {shown}"));
            None
        }
    }
}

/// `research` and what `main` does before it: the exit code of a real run.
fn research(args: &Args, store: &Path, budget: f64, seconds: f64, env: &Env) -> i32 {
    let Some(claude) = args.claude.clone().filter(|claude| !claude.is_empty()) else {
        return refuse(
            NAME,
            "no claude binary (--claude, CLAUDE_CODE_EXECPATH or PATH)",
        );
    };
    let Some(mem) = env::sibling_mem() else {
        return refuse(NAME, "cannot find the mem binary beside this one");
    };
    let mut vars = env.vars().clone();
    env::without_headless_vars(&mut vars);
    let package = env::package_of(env).unwrap_or(env::Package::Absent);
    let plan = Plan {
        question: &py::squash(args.question.as_deref().unwrap_or_default()),
        depth: &args.depth,
        budget,
        seconds,
    };
    interrupt::install();
    let ctx = |folder: &Path| Context {
        claude,
        store: store.to_owned(),
        session_env: mem_core::runner::session_env(&vars),
        child_env: env::child_env(mem_env(&vars, store), package.parent()),
        mem,
        settings: folder.join("settings.json"),
    };
    run::start(ctx, &plan, store, env)
}
