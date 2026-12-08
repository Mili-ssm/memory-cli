//! The rules block of the session start text (`commands/hooks.py`: `_index_choose_rules`, `_index_worse_line`,
//! `_index_rules_lines`, `_index_rules_block`; `commands/common.py`: `_rules_layout`, `_rules_digest`, `_rules_off`).

use super::super::Memory;
use super::choose::choose;
use super::digest::{read_digest, topics_of};
use super::layout::{Speaking, block, index_lines, more_line, not_fitted_count};
use crate::config::{Env, data_dir};
use crate::memories::Unsupported;

/// The numbers `session_index` reports for the block.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub rules: usize,
    pub rules_left: usize,
    pub rules_chars: usize,
}

/// What the session start text takes from the rules: the block, its numbers and the "Got worse" line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Start {
    pub lines: Vec<String>,
    pub stats: Stats,
    pub worse: Vec<String>,
}

pub(super) fn layout(env: &Env) -> &'static str {
    match env.get_exact("MEM_RULES_LAYOUT") {
        Some("grouped") => "grouped",
        Some("digest") => "digest",
        _ => "flat",
    }
}

/// The rules of a session start: `project` is the project's memories already marked `from repository` where git
/// tracks them, `global` the global folder's, unfiltered.
///
/// # Errors
/// [`Unsupported`] for a digest file Python's `json` reads and Rust does not; the caller defers to Python.
pub fn start(
    project: &[Memory],
    global: &[Memory],
    today: &str,
    env: &Env,
) -> Result<Start, Unsupported> {
    if env.get_exact("MEM_LOADED_RULES") == Some("off") {
        return Ok(Start::default());
    }
    let choice = choose(project, global, today);
    let worse = match choice.worse_loaded() {
        0 => Vec::new(),
        1 => vec!["Got worse: 1 loaded lesson needs a decision (mem curate).".to_owned()],
        n => vec![format!(
            "Got worse: {n} loaded lessons need a decision (mem curate)."
        )],
    };
    let layout = layout(env);
    let digest = read_digest(data_dir(env).as_deref())?;
    let topics = topics_of(global, today);
    let speaking = (!digest.is_empty()).then_some(Speaking {
        digest: &digest,
        topics: &topics,
    });
    let with_digest = block(&choice, layout, speaking).and_then(|mut lines| {
        lines.extend(index_lines(&choice, speaking)?);
        Ok(lines)
    });
    let lines = with_digest.unwrap_or_else(|_| {
        // a failure in the digest leaves the block without it
        let plain = if layout == "digest" {
            "grouped"
        } else {
            layout
        };
        let mut lines = block(&choice, plain, None).unwrap_or_default();
        lines.extend(more_line(&choice));
        lines
    });
    let stats = Stats {
        rules: choice.loaded.len(),
        rules_left: not_fitted_count(&choice),
        rules_chars: lines.join("\n").chars().count(),
    };
    Ok(Start {
        lines,
        stats,
        worse,
    })
}
