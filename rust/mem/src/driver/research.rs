//! `mem-research` (`entry/research.py`, `research/pipeline.py`): answer a question from memory, then (by depth) check
//! notes and the question against the web. One model session per step, one spend ledger for the whole run, every
//! step's input and output kept in the run folder.
//!
//! Every depth is served natively, with its web, check, verdict and apply steps, and `--self-check`
//! (`driver::self_check`). The depths with a web step are refused under `MEM_SANDBOX=1`,
//! before any session or folder.

//! A model's answer, its files and its report are untrusted: an odd one gives what Python gives (a stop, a failed
//! run), never a panic, and what a model or `mem` wrote is shown with its control characters escaped.

mod cli;
mod contrast;
mod dry_run;
mod memory;
mod notes;
mod report;
mod run;
mod text;
mod verdict;
mod web;

use crate::driver::start;
use crate::driver::{EXIT_USAGE, env, refuse};
use crate::protocol::{self, Preflight};
use cli::{Args, Parsed};
use contrast::Web;
use mem_core::config::{Env, STORE_MARKER};
use mem_core::files::is_file;
use mem_core::platform::{interrupt, text_mode};
use mem_core::py;
use mem_core::research::{load_terms, question_problem};
use run::{Context, Plan};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const NAME: &str = "mem-research";

/// What a session of this driver does not read from the user's account: `~/.claude/CLAUDE.md` (measured: with
/// `--setting-sources project` it is still loaded when the folder lies under home, 17,433 input tokens against 5,625)
/// and the automatic memory. Python sets neither: a wanted difference, and the other drivers keep their environment.
const SESSION_FLAGS: [(&str, &str); 2] = [
    ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1"),
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
];

/// `headless.session_env` plus [`SESSION_FLAGS`]: set on the environment given to the child, never on this process.
fn session_env(vars: &HashMap<String, String>) -> HashMap<String, String> {
    let mut env = mem_core::runner::session_env(vars);
    for (name, value) in SESSION_FLAGS {
        env.insert(name.to_owned(), value.to_owned());
    }
    env
}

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

/// `entry/research.py::main` for the argv `args`: the exit code, or `None` for what Python must answer (a
/// `MEM_IMPL=python`, which forces the Python entry).
#[must_use]
pub fn answer(args: &[OsString], env: &Env) -> Option<i32> {
    if env.get_exact("MEM_IMPL") == Some("python") {
        return None;
    }
    match protocol::preflight(env) {
        Preflight::Go => {}
        Preflight::Refused(refusal) => return Some(refusal.print()),
        Preflight::Defer(_) => {
            return Some(refuse(
                NAME,
                "an environment variable is not text this build can read",
            ));
        }
    }
    match cli::parse(args, env) {
        Parsed::Run(args) => Some(serve(&args, env)),
        Parsed::SelfCheck => Some(crate::driver::self_check::command(env)),
        Parsed::Exit(code) => Some(code),
    }
}

fn serve(args: &Args, env: &Env) -> i32 {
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
    let Some(store) = store_of(args, env) else {
        return EXIT_USAGE;
    };
    let limits = limits(&args.depth);
    let budget = args.budget.unwrap_or(limits.budget);
    if args.dry_run {
        return dry_run::show(args, &limits, budget, &store, env);
    }
    research(args, &store, &limits, budget, env)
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
fn research(args: &Args, store: &Path, limits: &Limits, budget: f64, env: &Env) -> i32 {
    let question = py::squash(args.question.as_deref().unwrap_or_default());
    let web = match web_gate(args, &question, limits, env) {
        Ok(web) => web,
        Err(code) => return code,
    };
    let Some(claude) = args.claude.clone().filter(|claude| !claude.is_empty()) else {
        return refuse(NAME, start::NO_CLAUDE);
    };
    let Some(mem) = env::sibling_mem() else {
        return refuse(NAME, "cannot find the mem binary beside this one");
    };
    let mut vars = env.vars().clone();
    env::without_headless_vars(&mut vars);
    let package = env::package_of(env).unwrap_or(env::Package::Absent);
    let plan = Plan {
        question: &question,
        depth: &args.depth,
        budget,
        seconds: limits.seconds,
        web,
    };
    interrupt::install();
    let ctx = |folder: &Path| Context {
        claude,
        store: store.to_owned(),
        session_env: session_env(&vars),
        child_env: env::child_env(mem_env(&vars, store), package.parent()),
        mem,
        settings: folder.join("settings.json"),
    };
    run::start(ctx, &plan, store, env)
}

/// The gate of a depth with a web step, before anything is written or started: the question must be one that may leave
/// the machine (no secret, no term of the owner's list, a list that can be read). The list is read once for the run.
/// `Err` is the exit code of a refusal.
fn web_gate<'a>(
    args: &'a Args,
    question: &str,
    limits: &Limits,
    env: &'a Env,
) -> Result<Option<Web<'a>>, i32> {
    if args.depth == "memory" {
        return Ok(None);
    }
    if mem_core::platform::sandbox::active(env) {
        return Err(refuse(
            NAME,
            &format!(
                "MEM_SANDBOX=1: a sandboxed session does not read the web; the depth {} is refused (use --depth memory)",
                args.depth
            ),
        ));
    }
    let terms = load_terms(env);
    let cleared = match question_problem(question, &terms) {
        Ok(cleared) => cleared,
        Err(problem) => {
            text_mode::write_stderr(&format!(
                "mem-research: {problem}; nothing was sent anywhere.\n"
            ));
            return Err(EXIT_USAGE);
        }
    };
    if let Some(notice) = cleared.notice {
        text_mode::write_stderr(&format!("mem-research: {}\n", notice.message()));
    }
    Ok(Some(Web {
        question: cleared.text,
        terms,
        contrast: &args.contrast,
        allow_hosts: &args.allow_hosts,
        env,
        pages: limits.pages,
        deep: args.depth == "deep",
    }))
}

#[cfg(test)]
mod tests {
    use super::cli::Args;
    use super::{SESSION_FLAGS, limits, session_env, web_gate};
    use mem_core::config::Env;
    use std::collections::HashMap;

    #[test]
    fn the_limits_of_each_depth() {
        for (depth, budget, pages) in [("memory", 0.25, 0), ("contrast", 0.5, 5), ("deep", 2.0, 15)]
        {
            let found = limits(depth);
            assert!((found.budget - budget).abs() < f64::EPSILON, "{depth}");
            assert_eq!(found.pages, pages, "{depth}");
            // under the 10 minutes a shell call of an agent may last
            assert!(found.seconds < 600.0, "{depth}");
        }
    }

    fn args(depth: &str) -> Args {
        Args {
            question: Some("what?".to_owned()),
            depth: depth.to_owned(),
            contrast: Vec::new(),
            store: None,
            claude: None,
            budget: None,
            allow_hosts: Vec::new(),
            runner: None,
            dry_run: false,
        }
    }

    #[test]
    fn a_sandboxed_session_may_run_the_memory_depth_only() {
        let sandboxed = Env::from_pairs([("MEM_SANDBOX", "1")]);
        for depth in ["contrast", "deep"] {
            let given = args(depth);
            let refused = web_gate(&given, "what?", &limits(depth), &sandboxed);
            assert_eq!(refused.err(), Some(2), "{depth}");
        }
        let given = args("memory");
        let allowed = web_gate(&given, "what?", &limits("memory"), &sandboxed);
        assert!(matches!(allowed, Ok(None)));
    }

    #[test]
    fn a_session_gets_the_two_flags_on_its_own_environment_and_this_process_keeps_its_own() {
        let vars: HashMap<String, String> =
            [("HOME", "/h"), ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "0")]
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .into();
        let env = session_env(&vars);
        assert_eq!(env["HOME"], "/h");
        for (name, value) in SESSION_FLAGS {
            assert_eq!(env[name], value, "{name}");
        }
        assert_eq!(vars["CLAUDE_CODE_DISABLE_CLAUDE_MDS"], "0");
    }
}
