//! `mem rules` without `--read` and `--unread` (`cmd_rules`, `_rules_print`, `_rules_more`, `_rules_unready_sentence`).

use super::super::command::scope;
use super::super::rules::{choose, failed_after_load, more_lines, parts};
use super::super::search::marks_at_start;
use super::super::{Memory, Outcome, PROJECT_DIR, defer, done};
use super::no_read_errors;
use crate::config::Env;
use std::path::Path;

const RULES_OFF_NOTICE: &str = "Loaded rules are switched off (plugin option loaded_rules): nothing below loads at session start.";

/// What `--more` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum More<'a> {
    /// Not asked: the rules block.
    No,
    /// `--more`: every lesson left out.
    All,
    /// `--more TOPIC`.
    Topic(&'a str),
}

/// What a call needs: the environment, the working folder, the store when it is a folder, the day, `--more` and
/// `--layout`.
pub struct Call<'a> {
    pub env: &'a Env,
    /// `MEM_SANDBOX=1`: no links, parents or children.
    pub sandboxed: bool,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
    pub today: &'a str,
    pub more: More<'a>,
    pub layout: Option<&'a str>,
}

/// `_rules_unready_sentence` for the case this port words: the loaded rules are off.
fn unready_sentence(unready: usize) -> String {
    format!(
        "{unready} established lesson{} no short form yet.",
        if unready == 1 { " has" } else { "s have" }
    )
}

fn lines_of(lines: &[String]) -> String {
    lines.iter().fold(String::new(), |mut out, line| {
        out.push_str(line);
        out.push('\n');
        out
    })
}

/// The memories of both scopes, the project's marked `from repository` where git tracks them.
fn load(call: &Call<'_>) -> Result<(Vec<Memory>, Vec<Memory>), Outcome> {
    let scopes = scope::load(call.env, call.cwd, call.store, call.sandboxed)?;
    no_read_errors(&scopes.project)?;
    no_read_errors(&scopes.global)?;
    let mut project = scopes.project;
    if let Some(root) = &scopes.root {
        let Ok(folder) = scopes.folders.memory_folder(root) else {
            return defer("a linked project folder");
        };
        let marks = marks_at_start(root, folder == root.join(PROJECT_DIR));
        for memory in project.iter_mut().filter(|m| marks.marks(&m.handle)) {
            memory.mark_repository();
        }
    }
    Ok((project, scopes.global))
}

/// Runs `mem rules`: the text, or the reason Python must answer.
#[must_use]
pub fn rules(call: &Call<'_>) -> Outcome {
    let (project, global) = match load(call) {
        Ok(loaded) => loaded,
        Err(outcome) => return outcome,
    };
    let choice = choose(&project, &global, call.today);
    let off = call.env.get_exact("MEM_LOADED_RULES") == Some("off");
    if choice.unready > 0 && !off {
        return Outcome::Defer(
            "lessons without a short form: Python asks the automatic fill".into(),
        );
    }
    let unready = unready_sentence(choice.unready);
    let mut out = String::new();
    if off {
        out.push_str(RULES_OFF_NOTICE);
        out.push('\n');
    }
    match call.more {
        More::No => {
            let Ok(parts) = parts(&choice, &global, call.layout, call.today, call.env) else {
                return Outcome::Defer("a digest Python reads differently".into());
            };
            if parts.block.is_empty() {
                out.push_str("No rules loaded.\n");
            } else {
                out.push_str(&lines_of(&parts.block));
            }
            out.push_str(&lines_of(&parts.index));
            if parts.block.is_empty() && choice.unready > 0 {
                out.push_str(&unready);
                out.push('\n');
            }
            let failed = failed_after_load(&choice);
            if !failed.is_empty() {
                out.push_str("Failed after it loaded:\n");
                out.push_str(&lines_of(&failed));
            }
        }
        more => {
            let topic = match more {
                More::Topic(topic) => Some(topic),
                _ => None,
            };
            out.push_str(&lines_of(&more_lines(&choice, topic)));
            if choice.unready > 0 {
                out.push_str(&unready);
                out.push('\n');
            }
        }
    }
    done(out, String::new(), 0)
}
