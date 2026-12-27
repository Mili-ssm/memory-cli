//! `mem show p:NAME[#HANDLE]` (`commands/read.py` `_show_project_handle`, `_project_synthesis_block`): the parts of
//! a project synthesis with their freshness, or one part's text and its stamp. Read-only.

use super::load;
use super::manage::existing;
use super::tree::{self, Freshness};
use super::{FOLDER, Unlocated, project_folders};
use crate::config::{Env, resolve_store};
use crate::memories::locations::Locations;
use crate::memories::names_a_link;
use crate::platform::sandbox;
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
}

/// `describe`.
pub(super) fn describe(state: Freshness) -> &'static str {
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
    let (memory, top) = match project_folders(env, cwd) {
        Ok(found) => found,
        Err(Unlocated::NoProject) => return PartShown::NoProject,
        Err(Unlocated::Refused(message, code)) => {
            return PartShown::Failed {
                message,
                refused: code == 2,
            };
        }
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
    let loaded = load::load_each(&memory);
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

/// What `--project NAME` names (`_other_projects` of `mem show`).
#[derive(Debug, PartialEq, Eq)]
pub enum NamedProject {
    /// A registered project.
    Registered,
    /// No project of that name: `mem: no project named NAME (see mem projects list)`, exit 2.
    Unknown,
    /// The registry or the store's links cannot be read: the message.
    Unreadable(String),
}

/// Looks `name` up in the registry, then among the slugs and aliases of the store's live links.
#[must_use]
pub fn named_project(env: &Env, name: &str) -> NamedProject {
    let unreadable = |why: &str| NamedProject::Unreadable(why.to_owned());
    let Ok(store) = resolve_store(None, env) else {
        return unreadable("cannot resolve the store path (MEM_STORE)");
    };
    let folders = Locations::with_store(env, sandbox::active(env), store.clone());
    let Ok(registry) = folders.registry() else {
        return unreadable(
            "the registry of projects cannot be read; repair or delete projects.json",
        );
    };
    if registry.iter().any(|entry| entry.name == name) {
        return NamedProject::Registered;
    }
    match store
        .filter(|s| s.is_dir())
        .map_or(Ok(false), |s| names_a_link(&s, name))
    {
        Ok(true) => NamedProject::Registered,
        Ok(false) => NamedProject::Unknown,
        Err(()) => unreadable("the links of the store cannot be read"),
    }
}
