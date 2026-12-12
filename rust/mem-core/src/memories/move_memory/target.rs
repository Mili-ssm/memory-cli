//! The project a memory moves to (`memories/move.py::resolve_target`, `_target_root`, `side_folder`): the parent
//! or a registered child of the project, its local memory folder and the paths between the two as the files carry
//! them. A target Python refuses, or words differently, is the [`Outcome::Defer`] of the call.

use crate::config::Env;
use crate::files::{is_dir, is_link, resolve};
use crate::memories::command::{Outcome, defer_byte_exact, defer_unported, refuse};
use crate::memories::search::Folders;
use crate::memories::{Memory, Unsupported};
use std::path::{Component, Path, PathBuf};

const PARENT: &str = "parent";
const LOCAL_FOLDER: &str = ".memory";

/// Where the memory goes: both project roots and the memory folder of the target.
pub(super) struct Target {
    pub(super) here: PathBuf,
    pub(super) root: PathBuf,
    pub(super) folder: PathBuf,
}

/// The normal components of an absolute path with no `..`; `None` for any other.
fn plain(path: &Path) -> Option<Vec<Component<'_>>> {
    let parts: Vec<_> = path
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    let rooted = path.is_absolute() && !parts.contains(&Component::ParentDir);
    rooted.then_some(parts)
}

/// `move.relative_path`: the path of project `of` from project `start` in POSIX form (`os.path.relpath`); `None`
/// for a path that is not absolute and plain.
pub(in crate::memories) fn relative_path(of: &Path, start: &Path) -> Option<String> {
    let (of, start) = (plain(of)?, plain(start)?);
    // `ntpath.relpath` compares case-insensitively and raises across drives: a pair that is equal only when case is
    // ignored, or another drive, is left to Python
    if cfg!(windows)
        && (of.first() != start.first()
            || of
                .iter()
                .zip(&start)
                .any(|(a, b)| a != b && a.as_os_str().eq_ignore_ascii_case(b.as_os_str())))
    {
        return None;
    }
    let common = of.iter().zip(&start).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = start[common..].iter().map(|_| "..".to_owned()).collect();
    parts.extend(
        of[common..]
            .iter()
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    Some(if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    })
}

fn unsupported<T>(result: Result<T, Unsupported>) -> Result<T, Outcome> {
    result.or_else(|_| defer_unported("a location Python resolves with side effects"))
}

/// What a sandboxed session says when the target is not there: it has no parents and no children, so Python's
/// refusal is known. `to` is a bare word, so `scrub` leaves it alone.
fn sandboxed_target(to: &str) -> Result<PathBuf, Outcome> {
    if to == PARENT {
        return Err(refuse(
            "no parent project with a memory folder: nothing to move to",
        ));
    }
    if to.contains(['/', '\\']) {
        return defer_unported("a target path that Python's message scrubs");
    }
    Err(refuse(&format!(
        "{to} is not the parent or a registered child project of this project: mem projects children lists them"
    )))
}

/// `_target_root`: the nearest parent for `parent`, else the registered child named by its path from the project
/// or by its name.
fn target_root(
    folders: &Folders,
    here: &Path,
    to: &str,
    sandboxed: bool,
) -> Result<PathBuf, Outcome> {
    if sandboxed {
        return sandboxed_target(to);
    }
    if to == PARENT {
        let parents = unsupported(folders.parents(here))?;
        return parents
            .into_iter()
            .next()
            .map_or_else(|| defer_byte_exact("no parent project: Python refuses"), Ok);
    }
    let wanted = resolve(&here.join(to));
    let children = unsupported(folders.children(here))?;
    children
        .into_iter()
        .find(|child| child.path == wanted || child.name == to)
        .map_or_else(
            || defer_byte_exact("not a parent or a registered child project: Python refuses"),
            |child| Ok(child.path),
        )
}

/// `resolve_target` for a project and a target that both keep their memories in a local, plain `.memory/`.
pub(super) fn resolve_target(
    env: &Env,
    cwd: &Path,
    memory: &Memory,
    to: &str,
    sandboxed: bool,
) -> Result<Target, Outcome> {
    let folders = unsupported(Folders::new(env, sandboxed))?;
    let Some(here) = unsupported(folders.project_root(cwd, None))? else {
        return defer_unported("no project");
    };
    let source = unsupported(folders.memory_folder(&here))?;
    let in_source = memory.path.as_deref().and_then(Path::parent) == Some(source.as_path());
    if source != here.join(LOCAL_FOLDER) || !in_source {
        return defer_unported("a project whose memories are linked");
    }
    let root = target_root(&folders, &here, to, sandboxed)?;
    if root == here {
        return defer_byte_exact("the target is this project: Python refuses");
    }
    let folder = unsupported(folders.memory_folder(&root))?;
    if folder != root.join(LOCAL_FOLDER) || is_link(&root) || is_link(&folder) || !is_dir(&folder) {
        return defer_unported("a target memory folder Python refuses or words differently");
    }
    Ok(Target { here, root, folder })
}

// POSIX paths: on Windows they are not absolute
#[cfg(all(test, unix))]
mod tests {
    use super::relative_path;
    use std::path::Path;

    fn rel(of: &str, start: &str) -> Option<String> {
        relative_path(Path::new(of), Path::new(start))
    }

    #[test]
    fn a_path_is_shown_from_another_as_relpath_does() {
        assert_eq!(rel("/h/ws", "/h/ws/proj").as_deref(), Some(".."));
        assert_eq!(rel("/h/ws/proj/c", "/h/ws/proj").as_deref(), Some("c"));
        assert_eq!(rel("/h/a/x", "/h/ws/proj").as_deref(), Some("../../a/x"));
        assert_eq!(rel("/h/ws", "/h/ws").as_deref(), Some("."));
    }

    #[test]
    fn a_path_that_is_not_plain_has_no_relative_form() {
        assert_eq!(rel("h/ws", "/h/ws/proj"), None);
        assert_eq!(rel("/h/ws/../x", "/h/ws/proj"), None);
    }
}

#[cfg(test)]
mod sandbox_tests {
    use super::sandboxed_target;
    use crate::memories::command::Outcome;

    fn stderr_of(to: &str) -> Option<String> {
        match sandboxed_target(to) {
            Err(Outcome::Done {
                stderr, code: 2, ..
            }) => Some(stderr),
            _ => None,
        }
    }

    #[test]
    fn a_sandboxed_session_has_no_parent_and_no_child_to_move_to() {
        assert_eq!(
            stderr_of("parent").as_deref(),
            Some("mem: no parent project with a memory folder: nothing to move to\n")
        );
        assert_eq!(
            stderr_of("kid").as_deref(),
            Some(
                "mem: kid is not the parent or a registered child project of this project: mem projects children lists them\n"
            )
        );
    }

    #[test]
    fn a_target_path_is_left_to_python_which_scrubs_it() {
        assert!(matches!(sandboxed_target("a/b"), Err(Outcome::Defer(_))));
    }
}
