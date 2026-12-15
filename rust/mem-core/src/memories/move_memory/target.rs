//! The project a memory moves to (`memories/move.py::resolve_target`, `_target_root`, `side_folder`): the parent
//! or a registered child of the project, its local memory folder and the paths between the two as the files carry
//! them. A target Python refuses is the refusal of the call, worded as Python words it; one this port cannot word
//! is the [`Outcome::Defer`].

use crate::config::{Env, expand_user};
use crate::files::{is_dir, is_link, resolve};
use crate::memories::command::act::Call;
use crate::memories::command::{Outcome, defer_byte_exact, defer_unported, refuse};
use crate::memories::search::Folders;
use crate::memories::{Memory, Unsupported};
use std::path::{Component, Path, PathBuf};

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

/// `<project path>/m:<handle>`: where the memory lives, seen from the project `from`.
pub(in crate::memories) fn reference(of: &Path, from: &Path, handle: &str) -> Option<String> {
    Some(format!("{}/m:{handle}", relative_path(of, from)?))
}

/// `move.scrub`: `message` with each absolute path of `roots` (and the home folder) shown from the project. This
/// port words only a message that names none of them, so Python's rewriting never applies; any other is the
/// [`Outcome::Defer`] of the call.
pub(in crate::memories) fn scrubbed(
    env: &Env,
    message: String,
    roots: &[&Path],
) -> Result<String, Outcome> {
    let Ok(home) = expand_user("~", env) else {
        return defer_unported("a home folder Python resolves differently");
    };
    let names_a_root = roots
        .iter()
        .copied()
        .chain([home.as_path()])
        .any(|root| message.contains(root.to_string_lossy().as_ref()));
    if names_a_root {
        return defer_unported("a message that names a folder Python shows from the project");
    }
    Ok(message)
}

/// What `move.scrub` needs to word a message from the project `start`: the roots it names and the home folder.
pub(in crate::memories) struct Scrub {
    pub(in crate::memories) roots: Vec<PathBuf>,
    pub(in crate::memories) home: PathBuf,
    pub(in crate::memories) start: PathBuf,
}

impl Scrub {
    /// `move.scrub`: each root and the home folder, longest first, replaced by its path from `start` (`~` for the
    /// home folder). A root that is no plain absolute path has no such form and stays as it is.
    pub(in crate::memories) fn apply(&self, message: &str) -> String {
        let mut paths: Vec<&Path> = Vec::new();
        for path in self.roots.iter().chain([&self.home]) {
            if !paths.contains(&path.as_path()) {
                paths.push(path);
            }
        }
        paths.sort_by_key(|path| std::cmp::Reverse(path.to_string_lossy().chars().count()));
        paths.into_iter().fold(message.to_owned(), |text, path| {
            let shown = if path == self.home {
                Some("~".to_owned())
            } else {
                relative_path(path, &self.start)
            };
            shown.map_or(text.clone(), |shown| {
                text.replace(path.to_string_lossy().as_ref(), &shown)
            })
        })
    }
}

/// The answer `cmd_move` and `cmd_restore` give to a `ValueError`: the scrubbed message and exit 2, or the
/// hand-over when the message names a folder.
pub(in crate::memories) fn refusal(env: &Env, message: String, roots: &[&Path]) -> Outcome {
    scrubbed(env, message, roots).map_or_else(|deferred| deferred, |text| refuse(&text))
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
/// The [`Outcome::Defer`] for a location this port leaves to Python.
pub(in crate::memories) fn side_folder(
    folders: &Folders,
    store: Option<&Path>,
    root: &Path,
) -> Result<Result<(PathBuf, Keeping), &'static str>, Outcome> {
    let folder = unsupported(folders.memory_folder(root))?;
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
        return defer_unported("a memory folder of a shape this port does not read");
    };
    if symlinked {
        return Ok(Err("its memory folder or a folder above it is a symlink"));
    }
    if !is_dir(&folder) {
        return Ok(Err("it has no memory folder"));
    }
    Ok(Ok((folder, keeping)))
}

/// On Windows `Path` equality ignores case and `ntpath.relpath` raises across drives, so Python may accept a
/// `wanted` this port compares exactly: a path that is a child's only when case is ignored, or on another drive.
fn windows_may_match<'a>(
    wanted: &Path,
    here: &Path,
    children: impl IntoIterator<Item = &'a Path>,
) -> bool {
    let folded = |path: &Path| path.to_string_lossy().to_lowercase();
    let prefix = |path: &Path| {
        path.components()
            .next()
            .map(|part| folded(Path::new(part.as_os_str())))
    };
    cfg!(windows)
        && (prefix(wanted) != prefix(here)
            || children
                .into_iter()
                .any(|child| child != wanted && folded(child) == folded(wanted)))
}

/// `_target_root`: the nearest parent for `parent`, else the registered child named by its path from the project
/// or by its name.
fn target_root(call: &Call, folders: &Folders, here: &Path, to: &str) -> Result<PathBuf, Outcome> {
    if to == PARENT {
        let parents = unsupported(folders.parents(here))?;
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
    let (children, skipped) = unsupported(folders.children_and_skipped(here))?;
    // the registry, not only the children: a child spelled in another case is no child to an exact `starts_with`
    let registered = folders.registered_paths();
    if windows_may_match(&wanted, here, registered.iter().map(PathBuf::as_path)) {
        return defer_unported("a project path Windows compares without case or by drive");
    }
    if let Some(child) = children
        .into_iter()
        .find(|child| child.path == wanted || child.name == to)
    {
        return Ok(child.path);
    }
    if skipped {
        // Python names a linked child whose folder is missing: "the child X is unreachable: ..."
        return defer_unported("a linked child whose folder is missing");
    }
    Err(refusal(
        call.env,
        format!(
            "{to} is not the parent or a registered child project of this project: mem projects children lists them"
        ),
        &[here],
    ))
}

/// `resolve_target`: the project the memory goes to and its memory folder, or the refusal Python gives.
pub(super) fn resolve_target(call: &Call, memory: &Memory, to: &str) -> Result<Target, Outcome> {
    let folders = unsupported(Folders::new(call.env, call.sandboxed))?;
    let Some(here) = unsupported(folders.project_root(call.cwd, None))? else {
        return defer_unported("no project");
    };
    let source = unsupported(folders.memory_folder(&here))?;
    let in_source = memory.path.as_deref().and_then(Path::parent) == Some(source.as_path());
    let source_linked = linked(call.store, &source);
    if !in_source || !(source_linked || source == here.join(LOCAL_FOLDER)) {
        return defer_unported("a memory folder of a shape this port does not read");
    }
    let root = target_root(call, &folders, &here, to)?;
    if root == here {
        return defer_byte_exact("the target is this project: Python refuses");
    }
    let Some(shown) = relative_path(&root, &here) else {
        return defer_unported("a project path that is not plain");
    };
    let roots = [here.as_path(), root.as_path()];
    let (folder, keeping) = match side_folder(&folders, call.store, &root)? {
        Ok(found) => found,
        Err(why) => {
            let message = format!("cannot move to {shown}: {why}");
            return Err(refusal(call.env, message, &roots));
        }
    };
    if source_linked && keeping == Keeping::Local {
        return Err(refuse(
            "this project's memories are linked in the store and the target's are local: the copy would not reach the other machines",
        ));
    }
    Ok(Target { here, root, folder })
}

// POSIX paths: on Windows they are not absolute
#[cfg(all(test, unix))]
mod tests {
    use super::{Scrub, relative_path};
    use std::path::{Path, PathBuf};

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

    fn scrub(roots: &[&str]) -> Scrub {
        Scrub {
            roots: roots.iter().map(PathBuf::from).collect(),
            home: PathBuf::from("/h"),
            start: PathBuf::from("/h/ws/proj"),
        }
    }

    #[test]
    fn a_message_shows_each_root_from_the_project_longest_first() {
        let scrub = scrub(&["/h/ws", "/h/ws/proj"]);
        assert_eq!(
            scrub.apply(
                "[Errno 13] Permission denied: '/h/ws/proj/a.md' and '/h/ws/b.md' and '/h/c'"
            ),
            "[Errno 13] Permission denied: './a.md' and '../b.md' and '~/c'"
        );
    }

    #[test]
    fn a_root_that_is_the_home_folder_is_shown_as_a_tilde() {
        assert_eq!(scrub(&["/h", "/h/ws"]).apply("/h/x /h/ws/y"), "~/x ../y");
    }
}
