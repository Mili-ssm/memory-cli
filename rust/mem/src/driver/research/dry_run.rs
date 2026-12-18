//! `mem-research --dry-run`: says what would run and starts and changes nothing. The question is checked as a run
//! with a web step would check it.

use super::Limits;
use super::cli::Args;
use mem_core::config::Env;
use mem_core::platform::text_mode;
use mem_core::research::{load_terms, question_problem};
use std::path::Path;

/// The exit code (0 always, as Python's); the line goes to stdout, a notice from the gate to stderr.
pub(super) fn show(args: &Args, limits: &Limits, budget: f64, store: &Path, env: &Env) -> i32 {
    let verdict = if args.depth == "memory" {
        None
    } else {
        let question = args.question.as_deref().unwrap_or_default();
        Some(question_problem(question, &load_terms(env)))
    };
    let would = match &verdict {
        Some(Err(problem)) => format!("would stop: {problem}"),
        _ => "would start".to_owned(),
    };
    if let Some(Ok(question)) = &verdict
        && let Some(notice) = question.notice
    {
        text_mode::write_stderr(&format!("mem-research: {}\n", notice.message()));
    }
    let claude = args.claude.as_deref().filter(|claude| !claude.is_empty());
    text_mode::write_stdout(&format!(
        "depth: {}; budget: {budget:.2} USD; time limit: {:.0} min; pages: {}; claude: {}; store: {}; {would}\n",
        args.depth,
        limits.seconds / 60.0,
        limits.pages,
        claude.unwrap_or("(none)"),
        store.display()
    ));
    0
}
