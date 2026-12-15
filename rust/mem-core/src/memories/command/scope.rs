//! The memories a handle-based write command sees and the one it names (`commands/memory/shared.py::_memory_of`,
//! `_memory_pick`, `_moved_refused`): the project's and the global scope loaded, the memory of the chosen scope,
//! the refusal of the dead source of a move and the registry change that follows a project write.
//!
//! What Python words differently (a handle in no scope, so parents and children must be read; a global one a
//! parent project holds; a location it resolves with side effects) is the [`Outcome::Defer`] of the call.

use super::{Outcome, defer_shape, defer_unported, plan_registry, refuse, refuse_unreachable};
use crate::config::{self, Env};
use crate::memories::locations::register;
use crate::memories::move_memory::target::relative_path;
use crate::memories::search::MAX_PARENT_FILES;
use crate::memories::search::{Bases, Folders, shown_path};
use crate::memories::{Memory, Scope, load_memories, load_memories_within};
use std::path::{Path, PathBuf};

/// The two scopes of a call.
pub(in crate::memories) struct Scopes<'a> {
    pub(in crate::memories) folders: Folders<'a>,
    cwd: PathBuf,
    /// The project root, when the working folder is in one.
    pub(in crate::memories) root: Option<PathBuf>,
    /// The folder the project's memories were read from (`memory_folder(root)`).
    pub(in crate::memories) project_folder: Option<PathBuf>,
    pub(in crate::memories) project: Vec<Memory>,
    pub(in crate::memories) global: Vec<Memory>,
}

/// Loads both scopes; `sandboxed` (a `MEM_SANDBOX=1` session) narrows the project scope to its own `.memory/`, with no
/// link, parents or children. `Defer` for a project root, a link Python resolves with a write (the shape is the reason) or a global folder Python resolves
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
    let (project_folder, project) = match &root {
        Some(root) => match folders.memory_folder_or_stop(root) {
            Ok(Ok(folder)) => {
                let memories = load_memories(&folder, Scope::Project);
                (Some(folder), memories)
            }
            Ok(Err(message)) => return Err(refuse_unreachable(&message)),
            Err(shape) => return defer_shape(shape),
        },
        None => (None, Vec::new()),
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
        project_folder,
        project,
        global,
    })
}

/// How a command words the handle it cannot find in the chosen scope.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::memories) enum Naming {
    /// A command outside `_GLOBAL_FLAG_COMMANDS` (`triage`).
    Plain,
    /// A command of `_GLOBAL_FLAG_COMMANDS`: the refusal that names a parent holding a global handle also says to
    /// pass `--global`.
    GlobalFlag,
    /// `move`: a handle held by no memory of the project is refused as `no memory named m:H in this project`, with
    /// no look at the parents, the children or the global scope.
    ProjectOnly,
}

/// Another project that holds a handle, as `_parent_message` words it.
struct Holder {
    relation: &'static str,
    /// `name (path from here)`.
    owner: String,
    /// The `--to` of the move that brings the memory here.
    to: String,
}

fn bare(handle: &str) -> &str {
    handle.strip_prefix("m:").unwrap_or(handle)
}

impl Scopes<'_> {
    /// `_memory_refused`, its first half: a record that could not be read is refused as Python words it, `mem:
    /// <shown path>: <error>`. A YAML error whose text this port cannot give as PyYAML does, and a location
    /// `shown_path` resolves differently, are deferred.
    pub(in crate::memories) fn refuse_unreadable(
        &self,
        env: &Env,
        memory: &Memory,
    ) -> Result<(), Outcome> {
        let Some(error) = &memory.error else {
            return Ok(());
        };
        if error.starts_with("YAMLError:") {
            return defer_unported("a YAML error Python words itself");
        }
        let Some(path) = memory.path.as_deref() else {
            return defer_unported("a record without a path");
        };
        let (Ok(store), Ok(home)) = (
            config::resolve_store(None, env),
            config::expand_user("~", env),
        ) else {
            return defer_unported("a store or home Python resolves differently");
        };
        let bases = Bases {
            project: self.root.as_deref(),
            store: store.as_deref(),
            home: Some(&home),
        };
        Err(refuse(&format!("{}: {error}", shown_path(path, &bases))))
    }

    /// `_memory_of` for one handle: the memory the handle (with or without `m:`) names, from the chosen scope or,
    /// without `--global`, the global one when the project holds none. `Err` is Python's refusal, or a deferral
    /// (see [`Scopes::pick`]).
    pub(in crate::memories) fn chosen(
        &self,
        handle: &str,
        is_global: bool,
        naming: Naming,
    ) -> Result<&Memory, Outcome> {
        if naming == Naming::ProjectOnly {
            let name = bare(handle);
            return held(&self.project, name)
                .ok_or_else(|| refuse(&format!("no memory named m:{name} in this project")));
        }
        Ok(self.pick(&[handle], is_global, naming)?.remove(0))
    }

    /// `_parent_refused`, then `_memory_pick`: the memories of `handles`, all in the first scope of the call that
    /// holds all of them (the global one with `--global`, else the project's, then the global one). The refusals
    /// come in Python's order: a handle that sits in a parent or a child project, the first handle no scope holds,
    /// handles split across scopes. `Defer` where Python also prints a line this port does not (a child project
    /// it cannot read) or resolves locations with side effects.
    pub(in crate::memories) fn pick(
        &self,
        handles: &[&str],
        is_global: bool,
        naming: Naming,
    ) -> Result<Vec<&Memory>, Outcome> {
        let names: Vec<&str> = handles.iter().map(|h| bare(h)).collect();
        if let Some(refused) = self.in_another_project(&names, is_global, naming)? {
            return Err(refused);
        }
        let order: &[&[Memory]] = if is_global {
            &[&self.global]
        } else {
            &[&self.project, &self.global]
        };
        if let Some(missing) = handles
            .iter()
            .find(|h| !order.iter().any(|scope| held(scope, bare(h)).is_some()))
        {
            return Err(refuse(&format!("no memory named {missing}")));
        }
        let Some(scope) = order
            .iter()
            .find(|scope| names.iter().all(|name| held(scope, name).is_some()))
        else {
            let shown: Vec<String> = names.iter().map(|name| format!("m:{name}")).collect();
            return Err(refuse(&format!(
                "{} are in different scopes: both must be in the same one.",
                shown.join(" and ")
            )));
        };
        Ok(names.iter().filter_map(|name| held(scope, name)).collect())
    }

    /// `_parent_refused`: the refusal for a handle that sits in a parent project, or in a child project when no
    /// global memory has it, and not in the chosen scope (the project's own handle wins over the parent's).
    fn in_another_project(
        &self,
        names: &[&str],
        is_global: bool,
        naming: Naming,
    ) -> Result<Option<Outcome>, Outcome> {
        let own = if is_global {
            &self.global
        } else {
            &self.project
        };
        for name in names.iter().filter(|name| held(own, name).is_none()) {
            let named_in_global = held(&self.global, name).is_some();
            if let Some(holder) = self.parent_holder_of(name)? {
                let hint = if naming == Naming::GlobalFlag && named_in_global {
                    "; to change the global record, pass --global"
                } else {
                    ""
                };
                return Ok(Some(refuse(&format!("{}{hint}", holder.message(name)))));
            }
            if !named_in_global && let Some((child, path)) = self.child_holder(name)? {
                let holder = Holder {
                    relation: "child",
                    owner: format!("{child} ({})", self.relative_to_here(&path)?),
                    to: "parent".to_owned(),
                };
                return Ok(Some(refuse(&holder.message(name))));
            }
        }
        Ok(None)
    }

    /// `visible.parent_holders` for one handle, as the holder `_parent_message` words: the nearest parent project
    /// whose memories hold it.
    fn parent_holder_of(&self, name: &str) -> Result<Option<Holder>, Outcome> {
        let Some(parent) = self.parent_holder(name)? else {
            return Ok(None);
        };
        let project = self.root.as_deref().unwrap_or(&self.cwd);
        let Some(to) = relative_path(project, &parent) else {
            return defer_unported("a project path that is not plain");
        };
        let Some(folder_name) = parent.file_name() else {
            return defer_unported("a project folder with no name");
        };
        Ok(Some(Holder {
            relation: "parent",
            owner: format!(
                "{} ({})",
                folder_name.to_string_lossy(),
                self.relative_to_here(&parent)?
            ),
            to,
        }))
    }

    /// `_parent_message` as `--read` answers it: the refusal for a handle the project does not hold but a parent
    /// project does.
    pub(in crate::memories) fn parent_refusal(
        &self,
        name: &str,
    ) -> Result<Option<Outcome>, Outcome> {
        Ok(self
            .parent_holder_of(name)?
            .map(|holder| refuse(&holder.message(name))))
    }

    /// `_relative_to_here`: the path of a project folder from the working folder.
    fn relative_to_here(&self, folder: &Path) -> Result<String, Outcome> {
        relative_path(folder, &self.cwd)
            .map_or_else(|| defer_unported("a project path that is not plain"), Ok)
    }

    /// `visible.parent_holders`: the nearest parent project whose memories hold the handle.
    fn parent_holder(&self, name: &str) -> Result<Option<PathBuf>, Outcome> {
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
                return Ok(Some(parent));
            }
        }
        Ok(None)
    }

    /// `visible.child_holders`: the registry name and folder of the first child project whose memories hold the
    /// handle. Python skips a child it cannot read with a line on stderr, which this port does not print: `Defer`.
    fn child_holder(&self, name: &str) -> Result<Option<(String, PathBuf)>, Outcome> {
        let Some(root) = &self.root else {
            return Ok(None);
        };
        let Ok((children, skipped)) = self.folders.children_and_skipped(root) else {
            return defer_unported("children Python resolves with side effects");
        };
        if skipped {
            return defer_unported("a child project whose linked folder is missing");
        }
        let mut holder = None;
        for child in children {
            let Some(found) =
                load_memories_within(&child.folder, Scope::Project, MAX_PARENT_FILES, || false)
            else {
                return defer_unported("a child project over the file limit");
            };
            if holder.is_none() && found.iter().any(|m| m.handle == name) {
                holder = Some((child.name, child.path));
            }
        }
        Ok(holder)
    }
}

impl Holder {
    /// `_parent_message` without the global hint.
    fn message(&self, name: &str) -> String {
        format!(
            "m:{name} belongs to the {} project {}: run the command there, or from there move it here: mem move m:{name} --to {}",
            self.relation, self.owner, self.to
        )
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
