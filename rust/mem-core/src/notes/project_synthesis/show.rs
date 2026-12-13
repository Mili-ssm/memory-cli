//! `mem show p:NAME[#HANDLE]` (`commands/read.py` `_show_project_handle`, `_project_synthesis_block`): the parts of
//! a project synthesis with their freshness, or one part's text and its stamp. Read-only; a shape this port does not
//! read exactly as Python does is [`PartShown::Defer`], answered before anything is printed.

use super::load;
use super::manage::existing;
use super::tree::{self, Freshness};
use super::{FOLDER, locate_project};
use crate::config::Env;
use crate::py;
use std::path::Path;

/// What showing one `p:` argument gives.
#[derive(Debug, PartialEq, Eq)]
pub enum PartShown {
    /// The block to print.
    Block(String),
    /// `mem: <message>` on stderr and a `(not found)` block; `refused` is the exit status 2 (else 1).
    Failed { message: String, refused: bool },
    /// The session is in no project: `mem: not inside a project`, and the call stops.
    NoProject,
    /// Python must answer.
    Defer(&'static str),
}

/// `describe`.
fn describe(state: Freshness) -> &'static str {
    match state {
        Freshness::Fresh => "fresh: its files are as they were when it was written",
        Freshness::Changed => {
            "possibly stale: its files changed since it was written; check them before relying on it"
        }
        Freshness::Unknown => "unknown: not a git project or its commit is gone; check the files",
    }
}

fn unavailable(message: String) -> PartShown {
    PartShown::Failed {
        message,
        refused: false,
    }
}

/// Shows `reference` (`p:NAME` or `p:NAME#HANDLE`) of the project the session is in.
#[must_use]
pub fn show_part(env: &Env, cwd: &Path, reference: &str) -> PartShown {
    let (memory, top) = match locate_project(env, cwd) {
        Ok(Some(found)) => found,
        Ok(None) => return PartShown::NoProject,
        Err(why) => return PartShown::Defer(why),
    };
    let text = reference.strip_prefix("p:").unwrap_or(reference);
    let (name, handle) = match text.split_once('#') {
        Some((_, "")) => {
            return PartShown::Failed {
                message: format!(
                    "{} has an empty part handle after `#`",
                    py::repr::repr(reference)
                ),
                refused: true,
            };
        }
        Some((name, handle)) => (name, Some(handle)),
        None => (text, None),
    };
    let Ok(loaded) = load::load_each(&memory) else {
        return PartShown::Defer("a project synthesis this port does not read");
    };
    let broken = format!("{FOLDER}/{name}.md");
    if let Some((path, error)) = loaded.broken.iter().find(|(path, _)| *path == broken) {
        return unavailable(format!("{path} cannot be read: {error}"));
    }
    let Some(parts) = loaded.parts(name) else {
        return unavailable(format!(
            "no project synthesis {}; parts that exist: {}",
            py::repr::repr(name),
            existing(&loaded)
        ));
    };
    let Some(handle) = handle else {
        let lines: Vec<String> = parts
            .iter()
            .map(|part| {
                let state = tree::freshness(&top, part.commit.as_deref(), &part.paths);
                format!(
                    "p:{name}#{}\t{}\t{}",
                    part.handle,
                    state.word(),
                    part.heading
                )
            })
            .collect();
        return PartShown::Block(lines.join("\n"));
    };
    let Some(part) = parts.iter().find(|part| part.handle == handle) else {
        return unavailable(format!(
            "no part {} in {name}; parts that exist: {}",
            py::repr::repr(handle),
            existing(&loaded)
        ));
    };
    let state = tree::freshness(&top, part.commit.as_deref(), &part.paths);
    PartShown::Block(format!(
        "== p:{name}#{} ({})\n{}\n\n{}\n{}",
        part.handle,
        describe(state),
        part.heading,
        part.body,
        part.stamp
    ))
}
