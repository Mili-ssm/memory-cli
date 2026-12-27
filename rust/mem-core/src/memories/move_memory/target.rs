//! The project a memory moves to (`memories/move.py::resolve_target`, `_target_root`, `side_folder`): the parent
//! or a registered child of the project, its local memory folder and the paths between the two as the files carry
//! them. A target Python refuses is the refusal of the call, worded as Python words it.

use crate::config::{Env, expand_user};
use crate::files::{is_dir, is_link, resolve};
use crate::memories::command::act::Call;
use crate::memories::command::{Outcome, cannot_resolve, refuse};
use crate::memories::folders::Folders;
pub(in crate::memories) use crate::memories::scrub::{Scrub, relative_path};
use crate::memories::{Memory, Unsupported};
use std::path::{Path, PathBuf};

const PARENT: &str = "parent";
const LOCAL_FOLDER: &str = ".memory";
/// `project_links.PROJECTS_DIR`: where the store keeps the folders of linked projects.
const LINKED_FOLDER: &str = "projects";

/// Where the memory goes: both project roots and the memory folder of the target.
pub(super) struct Target {
    pub(super) here: PathBuf,
    pub(super) root: PathBuf,
    pub(super) folder: PathBuf,
}

/// A location that cannot be resolved is the refusal of the call.
pub(in crate::memories) fn resolved<T>(result: Result<T, Unsupported>) -> Result<T, Outcome> {
    result.map_err(|why| cannot_resolve(&why))
}

/// `<project path>/m:<handle>`: where the memory lives, seen from the project `from`.
pub(in crate::memories) fn reference(of: &Path, from: &Path, handle: &str) -> Option<String> {
    Some(format!("{}/m:{handle}", relative_path(of, from)?))
}

/// The answer `cmd_move` and `cmd_restore` give to a `ValueError`: the message with each folder of `roots` and the
/// home folder shown from the first one (`move.scrub`), exit 2.
pub(in crate::memories) fn refusal(env: &Env, message: &str, roots: &[&Path]) -> Outcome {
    let scrub = Scrub {
        roots: roots.iter().map(|root| root.to_path_buf()).collect(),
        home: expand_user("~", env).unwrap_or_else(|_| PathBuf::from("~")),
        start: roots
            .first()
            .map_or_else(PathBuf::new, |root| root.to_path_buf()),
    };
    refuse(&scrub.apply(message))
}

/// The refusal for a project path that has no form from `start` (another drive on Windows).
pub(in crate::memories) fn no_relative(of: &Path, start: &Path) -> Outcome {
    refuse(&format!(
        "the path of {} cannot be written from {}; nothing was written.",
        of.display(),
        start.display()
    ))
}

/// Where a project keeps its memories.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::memories) enum Keeping {
    /// Its own `.memory/` folder.
    Local,
    /// A folder `<store>/projects/<slug>` of the store.
    Linked,
}

/// `move._linked`: the folder is one of the store's `projects/` folders.
fn linked(store: Option<&Path>, folder: &Path) -> bool {
    store.is_some_and(|store| folder.parent() == Some(store.join(LINKED_FOLDER).as_path()))
}

/// `safe_io.refuse_symlink_chain` as a question: `root` or a component of `path` below it is a symlink (or `path`
/// is not below `root`).
pub(in crate::memories) fn through_symlink(root: &Path, path: &Path) -> bool {
    if is_link(root) {
        return true;
    }
    let Ok(below) = path.strip_prefix(root) else {
        return true;
    };
    let mut current = root.to_path_buf();
    below.components().any(|part| {
        current.push(part);
        is_link(&current)
    })
}

/// `move.side_folder` for the project at `root`: its memory folder and how it is kept; the inner `Err` is the text
/// of the `ValueError` Python raises for a folder it refuses.
///
/// # Errors
/// The refusal for a location that cannot be resolved.
pub(in crate::memories) fn side_folder(
    folders: &Folders,
    store: Option<&Path>,
    root: &Path,
) -> Result<Result<(PathBuf, Keeping), &'static str>, Outcome> {
    let folder = resolved(folders.memory_folder(root))?;
    let (keeping, symlinked) = if linked(store, &folder) {
        (
            Keeping::Linked,
            folder
                .parent()
                .is_none_or(|parent| through_symlink(parent, &folder)),
        )
    } else if folder == root.join(LOCAL_FOLDER) {
        (Keeping::Local, through_symlink(root, &folder))
    } else {
        return Ok(Err(
            "its memory folder is not a folder this command may write",
        ));
    };
    if symlinked {
        return Ok(Err("its memory folder or a folder above it is a symlink"));
    }
    if !is_dir(&folder) {
        return Ok(Err("it has no memory folder"));
    }
    Ok(Ok((folder, keeping)))
}

/// Python's `Path` equality: without case on Windows.
fn same(a: &Path, b: &Path) -> bool {
    a == b
        || (cfg!(windows)
            && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
}

/// `_target_root`: the nearest parent for `parent`, else the registered child named by its path from the project
/// or by its name.
fn target_root(call: &Call, folders: &Folders, here: &Path, to: &str) -> Result<PathBuf, Outcome> {
    if to == PARENT {
        let parents = resolved(folders.parents(here))?;
        return parents.into_iter().next().map_or_else(
            || {
                Err(refuse(
                    "no parent project with a memory folder: nothing to move to",
                ))
            },
            Ok,
        );
    }
    let wanted = resolve(&here.join(to));
    let (children, unreachable) = resolved(folders.children_and_unreachable(here))?;
    if let Some(child) = children
        .into_iter()
        .find(|child| same(&child.path, &wanted) || child.name == to)
    {
        return Ok(child.path);
    }
    if let Some(child) = unreachable
        .iter()
        .find(|child| same(&child.path, &wanted) || child.name == to)
    {
        let message = format!("the child {} is unreachable: {}", child.name, child.problem);
        return Err(refusal(call.env, &message, &[here]));
    }
    Err(refusal(
        call.env,
        &format!(
            "{to} is not the parent or a registered child project of this project: mem projects children lists them"
        ),
        &[here],
    ))
}

/// `resolve_target`: the project the memory goes to and its memory folder, or the refusal Python gives.
pub(super) fn resolve_target(call: &Call, memory: &Memory, to: &str) -> Result<Target, Outcome> {
    let folders = resolved(Folders::new(call.env, call.sandboxed))?;
    let Some(here) = resolved(folders.project_root(call.cwd, None))? else {
        return Err(refuse(&format!("m:{} is not in a project", memory.handle)));
    };
    let source = resolved(folders.memory_folder(&here))?;
    let root = target_root(call, &folders, &here, to)?;
    if same(&root, &here) {
        return Err(refuse("the target is this project"));
    }
    let Some(shown) = relative_path(&root, &here) else {
        return Err(no_relative(&root, &here));
    };
    let roots = [here.as_path(), root.as_path()];
    let (folder, keeping) = match side_folder(&folders, call.store, &root)? {
        Ok(found) => found,
        Err(why) => {
            let message = format!("cannot move to {shown}: {why}");
            return Err(refusal(call.env, &message, &roots));
        }
    };
    if linked(call.store, &source) && keeping == Keeping::Local {
        return Err(refuse(
            "this project's memories are linked in the store and the target's are local: the copy would not reach the other machines",
        ));
    }
    Ok(Target { here, root, folder })
}
