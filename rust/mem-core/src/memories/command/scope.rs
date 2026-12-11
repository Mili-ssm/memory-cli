//! The memories a handle-based write command sees and the one it names (`commands/memory/shared.py::_memory_of`,
//! `_memory_pick`, `_moved_refused`): the project's and the global scope loaded, the memory of the chosen scope,
//! the refusal of the dead source of a move and the registry change that follows a project write.
//!
//! What Python words differently (a handle in no scope, so parents and children must be read; a global one a
//! parent project holds; a location it resolves with side effects) is the [`Outcome::Defer`] of the call.

use super::{Outcome, defer_byte_exact, defer_unported, plan_registry, refuse};
use crate::config::Env;
use crate::memories::locations::register;
use crate::memories::search::Folders;
use crate::memories::{Memory, Scope, load_memories};
use std::path::{Path, PathBuf};

/// The two scopes of a call.
pub(in crate::memories) struct Scopes<'a> {
    pub(in crate::memories) folders: Folders<'a>,
    cwd: PathBuf,
    /// The project root, when the working folder is in one.
    pub(in crate::memories) root: Option<PathBuf>,
    pub(in crate::memories) project: Vec<Memory>,
    pub(in crate::memories) global: Vec<Memory>,
}

/// Loads both scopes; `sandboxed` (a `MEM_SANDBOX=1` session) narrows the project scope to its own `.memory/`, with no
/// link, parents or children. `Defer` for a project root, a linked project folder or a global folder Python resolves
/// with side effects or differently.
pub(in crate::memories) fn load<'a>(
    env: &'a Env,
    cwd: &Path,
    store: Option<&Path>,
    sandboxed: bool,
) -> Result<Scopes<'a>, Outcome> {
    let Ok(folders) = Folders::new(env, sandboxed) else {
        return defer_unported("a location Python resolves with side effects");
    };
    let Ok(root) = folders.project_root(cwd, None) else {
        return defer_unported("a project root Python resolves with side effects");
    };
    let project = match &root {
        Some(root) => match folders.memory_folder(root) {
            Ok(folder) => load_memories(&folder, Scope::Project),
            Err(_) => return defer_unported("a linked project folder"),
        },
        None => Vec::new(),
    };
    let global = match folders.memories_root(store) {
        Ok(Some(folder)) => load_memories(&folder, Scope::Global),
        Ok(None) => Vec::new(),
        Err(_) => return defer_unported("a global folder Python resolves differently"),
    };
    Ok(Scopes {
        folders,
        cwd: cwd.to_path_buf(),
        root,
        project,
        global,
    })
}

impl Scopes<'_> {
    /// The memory the handle (with or without `m:`) names: the chosen scope's, or, without `--global`, the global
    /// one when the project holds none (`_memory_pick` with the order project, global). `Defer` for everything
    /// Python words differently: a handle in neither scope inside a project (the children are asked), and a global
    /// one that a parent project holds too (`_parent_refused` names the parent).
    pub(in crate::memories) fn chosen(
        &self,
        handle: &str,
        is_global: bool,
        project_only: bool,
    ) -> Result<&Memory, Outcome> {
        let name = handle.strip_prefix("m:").unwrap_or(handle);
        if let Some(memory) = held(
            if is_global {
                &self.global
            } else {
                &self.project
            },
            name,
        ) {
            return Ok(memory);
        }
        let Some(memory) = held(&self.global, name).filter(|_| !is_global) else {
            if let Some(refused) = self.nowhere(&[handle], is_global)? {
                return Err(if project_only {
                    refuse(&format!("no memory named m:{name} in this project"))
                } else {
                    refused
                });
            }
            return defer_unported("the handle is not in the chosen scope");
        };
        if self.parent_holds(name)? {
            return defer_byte_exact("a parent project holds the handle: Python names it");
        }
        Ok(memory)
    }

    /// `_memory_missing` once `_parent_refused` found nothing to say: the refusal for the first of `handles` that no
    /// scope of the call holds. Only outside a project, where there are no children to ask; `Ok(None)` when a
    /// handle sits in a parent project (Python names it) or the call is inside a project.
    pub(in crate::memories) fn nowhere(
        &self,
        handles: &[&str],
        is_global: bool,
    ) -> Result<Option<Outcome>, Outcome> {
        if self.root.is_some() {
            return Ok(None);
        }
        let own = if is_global {
            &self.global
        } else {
            &self.project
        };
        let bare = |handle: &str| handle.strip_prefix("m:").unwrap_or(handle).to_owned();
        for handle in handles {
            if held(own, &bare(handle)).is_none() && self.parent_holds(&bare(handle))? {
                return Ok(None);
            }
        }
        let anywhere = |name: &str| {
            held(&self.global, name).is_some()
                || (!is_global && held(&self.project, name).is_some())
        };
        Ok(handles
            .iter()
            .find(|handle| !anywhere(&bare(handle)))
            .map(|handle| refuse(&format!("no memory named {handle}"))))
    }

    /// `visible.parent_holders`: whether a parent project's memories hold the handle.
    fn parent_holds(&self, name: &str) -> Result<bool, Outcome> {
        let Ok(parents) = self.folders.parents(&self.cwd) else {
            return defer_unported("parents Python resolves with side effects");
        };
        for parent in parents {
            let Ok(folder) = self.folders.memory_folder(&parent) else {
                return defer_unported("a linked parent folder");
            };
            if load_memories(&folder, Scope::Project)
                .iter()
                .any(|m| m.handle == name)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The memory of a scope with the handle: the last one, as the loaded dict keeps it.
pub(in crate::memories) fn held<'a>(scope: &'a [Memory], name: &str) -> Option<&'a Memory> {
    scope.iter().rev().find(|m| m.handle == name)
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

/// The registry write after a command, as `_act` does for a project memory: `Ok(None)` when none is made (a
/// sandboxed session writes no registry: `shared.register_project`).
pub(in crate::memories) fn registry(
    env: &Env,
    root: Option<&Path>,
    scope: Scope,
    today: &str,
    sandboxed: bool,
) -> Result<Option<register::Planned>, Outcome> {
    let Some(root) = root.filter(|_| scope == Scope::Project && !sandboxed) else {
        return Ok(None);
    };
    plan_registry(env, root, today)
}
