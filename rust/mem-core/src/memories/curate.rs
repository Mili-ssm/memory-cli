//! `mem curate` without options or with `--project` or `--global`: the read-only curation queue
//! (`commands/curate.py`: `cmd_curate`, `_curate_report`, `_curate_project_syntheses`).
//!
//! Read, decide, print: the memories of the asked scopes, their decision items and the lines of the queue
//! (`queue`). Everything Python words in another way, or reads further than this port does, is the
//! [`Outcome::Defer`] of the call, settled before anything is printed: a memory file that cannot be read (Python
//! names it on stderr), a location Python resolves with side effects, a project synthesis, a lesson whose balance
//! got worse. Nothing is written.

mod queue;

use super::curation::{Options, decisions, project_key};
use super::search::{Folders, forget_after_of, marks_at_start};
use super::{Attempts, Fill, Memory, Outcome, PROJECT_DIR, Scope, defer, done, load_memories};
use crate::config::{Env, data_dir};
use crate::files::{is_link, resolve};
use queue::{Scoped, Settings, lines};
use std::path::{Path, PathBuf};

const SYNTHESES_DIR: &str = "syntheses";
/// `project_syntheses.NAMES`.
const SYNTHESIS_NAMES: [&str; 4] = ["organization", "plans", "pending", "conventions"];

/// Which scopes `mem curate` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Only {
    Project,
    Global,
    Both,
}

/// What a call needs: the environment, the working folder, the store named or configured when it is a folder, and
/// the day.
pub struct Call<'a> {
    pub env: &'a Env,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
    pub only: Only,
    pub today: &'a str,
}

/// The folders of the scopes asked for, and what the project block needs.
struct Places {
    /// The project root and its memory folder, when the working folder is in a project.
    project: Option<(PathBuf, PathBuf)>,
    global: Option<PathBuf>,
}

fn places(call: &Call<'_>) -> Result<Places, Outcome> {
    let Ok(folders) = Folders::new(call.env) else {
        return defer("a location Python resolves with side effects");
    };
    let Ok(root) = folders.project_root(call.cwd, None) else {
        return defer("a project root Python resolves with side effects");
    };
    let project = match root {
        Some(root) => match folders.memory_folder(&root) {
            Ok(folder) if folder == root.join(PROJECT_DIR) => Some((root, folder)),
            Ok(_) | Err(_) => return defer("a linked project folder"),
        },
        None => None,
    };
    let Ok(global) = folders.memories_root(call.store) else {
        return defer("a global folder Python resolves differently");
    };
    Ok(Places { project, global })
}

/// Whether the project's synthesis folder holds nothing Python would read or name; `Defer` for anything else (a
/// file of a synthesis, a link where the folder or a file should be).
fn holds_no_synthesis(memory_folder: &Path) -> Result<bool, Outcome> {
    let folder = memory_folder.join(SYNTHESES_DIR);
    if is_link(&folder) {
        return defer("a linked folder of project syntheses");
    }
    for name in SYNTHESIS_NAMES {
        if std::fs::symlink_metadata(folder.join(format!("{name}.md"))).is_ok() {
            return defer("a project synthesis");
        }
    }
    Ok(true)
}

/// A scope as loaded: its memories, the memory folder and the project root (for a project scope).
struct Loaded {
    scope: Scope,
    memories: Vec<Memory>,
    root: Option<PathBuf>,
}

fn load(call: &Call<'_>, places: &Places) -> Result<Vec<Loaded>, Outcome> {
    let mut loaded = Vec::new();
    if call.only != Only::Global {
        let (root, memories) = match &places.project {
            Some((root, folder)) => (Some(root.clone()), load_memories(folder, Scope::Project)),
            None => (None, Vec::new()),
        };
        loaded.push(Loaded {
            scope: Scope::Project,
            memories,
            root,
        });
    }
    if call.only != Only::Project {
        let memories = places
            .global
            .as_deref()
            .map_or_else(Vec::new, |folder| load_memories(folder, Scope::Global));
        loaded.push(Loaded {
            scope: Scope::Global,
            memories,
            root: None,
        });
    }
    if loaded
        .iter()
        .flat_map(|l| &l.memories)
        .any(|m| m.error.is_some())
    {
        return defer("a memory file Python names on stderr");
    }
    Ok(loaded)
}

fn scope_words(only: Only) -> &'static str {
    match only {
        Only::Global => " --global",
        Only::Project => "",
        Only::Both => " --all",
    }
}

/// The decision items of every loaded scope (`_curate_decisions`).
fn found<'a>(
    loaded: &'a [Loaded],
    attempts: &Attempts,
    today: &str,
) -> Result<Vec<Scoped<'a>>, Outcome> {
    let mut scopes = Vec::new();
    for each in loaded {
        let key = match &each.root {
            Some(root) => match project_key(&resolve(root)) {
                Some(key) => Some(key),
                None => return defer("a project path that is not UTF-8"),
            },
            None => None,
        };
        let marks = each.root.as_deref().map(|root| marks_at_start(root, true));
        let items = decisions(
            &each.memories,
            today,
            Options {
                fill: Some(Fill {
                    attempts,
                    project_key: key.as_deref(),
                    tracked: marks.as_ref(),
                }),
                ..Options::default()
            },
        );
        let Ok(items) = items else {
            return defer("a day Python's date arithmetic overflows on");
        };
        scopes.push(Scoped {
            scope: each.scope,
            memories: each
                .memories
                .iter()
                .filter(|m| m.superseded_by.is_none())
                .collect(),
            found: items,
        });
    }
    Ok(scopes)
}

/// Runs `mem curate` for the scopes asked and answers with the queue; nothing is written.
#[must_use]
pub fn curate(call: &Call<'_>) -> Outcome {
    match report(call) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn report(call: &Call<'_>) -> Result<Outcome, Outcome> {
    let places = places(call)?;
    let loaded = load(call, &places)?;
    let Ok(attempts) = Attempts::read(data_dir(call.env).as_deref()) else {
        return defer("a fill attempts file only Python's json reads");
    };
    let no_project_synthesis = match (&places.project, call.only) {
        (Some((_, folder)), Only::Project | Only::Both) => holds_no_synthesis(folder)?,
        _ => false,
    };
    let scopes = found(&loaded, &attempts, call.today)?;
    let forget_after = |memory: &Memory| forget_after_of(call.env, call.store, memory);
    let settings = Settings {
        today: call.today,
        scope_words: scope_words(call.only),
        forget_after: &forget_after,
        no_project_synthesis,
    };
    let Ok(out) = lines(&scopes, &settings) else {
        return defer("a lesson whose balance got worse");
    };
    let stdout = if out.is_empty() {
        String::new()
    } else {
        format!("{}\n", out.join("\n"))
    };
    Ok(done(stdout, String::new(), 0))
}
