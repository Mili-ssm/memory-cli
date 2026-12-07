//! The memories a handle-based write command sees and the one it names (`commands/memory/shared.py::_memory_of`,
//! `_memory_pick`, `_moved_refused`): the project's and the global scope loaded, the memory of the chosen scope,
//! the refusal of the dead source of a move and the registry change that follows a project write.
//!
//! What Python words differently (a handle in no chosen scope, so parents and children must be read; a location it
//! resolves with side effects) is the [`Outcome::Defer`] of the call.

use super::{Outcome, defer, plan_registry, refuse};
use crate::config::Env;
use crate::memories::locations::register;
use crate::memories::search::Folders;
use crate::memories::{Memory, Scope, load_memories};
use std::path::{Path, PathBuf};

/// The two scopes of a call.
pub(in crate::memories) struct Scopes<'a> {
    pub(in crate::memories) folders: Folders<'a>,
    /// The project root, when the working folder is in one.
    pub(in crate::memories) root: Option<PathBuf>,
    pub(in crate::memories) project: Vec<Memory>,
    pub(in crate::memories) global: Vec<Memory>,
}

/// Loads both scopes; `Defer` for a project root, a linked project folder or a global folder Python resolves
/// with side effects or differently.
pub(in crate::memories) fn load<'a>(
    env: &'a Env,
    cwd: &Path,
    store: Option<&Path>,
) -> Result<Scopes<'a>, Outcome> {
    let Ok(folders) = Folders::new(env) else {
        return defer("a location Python resolves with side effects");
    };
    let Ok(root) = folders.project_root(cwd, None) else {
        return defer("a project root Python resolves with side effects");
    };
    let project = match &root {
        Some(root) => match folders.memory_folder(root) {
            Ok(folder) => load_memories(&folder, Scope::Project),
            Err(_) => return defer("a linked project folder"),
        },
        None => Vec::new(),
    };
    let global = match folders.memories_root(store) {
        Ok(Some(folder)) => load_memories(&folder, Scope::Global),
        Ok(None) => Vec::new(),
        Err(_) => return defer("a global folder Python resolves differently"),
    };
    Ok(Scopes {
        folders,
        root,
        project,
        global,
    })
}

impl Scopes<'_> {
    /// The memory the handle (with or without `m:`) names in the chosen scope; `Defer` for everything Python
    /// words differently (a handle in no chosen scope: the parents and children are asked; a global one without
    /// `--global`: the parents are asked).
    pub(in crate::memories) fn chosen(
        &self,
        handle: &str,
        is_global: bool,
    ) -> Result<&Memory, Outcome> {
        let name = handle.strip_prefix("m:").unwrap_or(handle);
        let scope = if is_global {
            &self.global
        } else {
            &self.project
        };
        match scope.iter().rev().find(|m| m.handle == name) {
            Some(memory) => Ok(memory),
            None => defer("the handle is not in the chosen scope"),
        }
    }
}

/// The refusal for a record that is the dead source of a `mem move`: `moved to` the project that holds it now.
pub(in crate::memories) fn moved(memory: &Memory) -> Option<Outcome> {
    let to = memory.moved_to.as_deref()?;
    let project = to.rsplit_once('/').map_or("", |(head, _)| head);
    Some(refuse(&format!(
        "m:{} moved to {project}: run it there",
        memory.handle
    )))
}

/// The registry write after a command, as `_act` does for a project memory: `Ok(None)` when none is made.
pub(in crate::memories) fn registry(
    env: &Env,
    root: Option<&Path>,
    scope: Scope,
    today: &str,
) -> Result<Option<register::Planned>, Outcome> {
    let Some(root) = root.filter(|_| scope == Scope::Project) else {
        return Ok(None);
    };
    plan_registry(env, root, today)
}
