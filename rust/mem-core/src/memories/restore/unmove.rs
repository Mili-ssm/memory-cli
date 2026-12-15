//! The undo of a move (`memories/move.py::unmove`, `_other_side`, `_require_last_hop`, driven by
//! `commands/memory/moves.py::_restore_text`): from either side, driven by the frontmatter only. The source returns
//! to active without its `moved_*` and `superseded_by` keys; the copy stays as a forgotten record that points back.
//!
//! Native for two projects that keep their memories in a plain local or store-linked folder, the other side one of
//! the parents or registered children. A message that names a folder (Python shows it from the project), a global
//! memory and a folder of another shape go to Python before any write.

use crate::config::expand_user;
use crate::memories::command::act::{Call, Effect, Failure, Plan};
use crate::memories::command::{Outcome, defer_unported, refuse};
use crate::memories::load;
use crate::memories::move_memory::target::{
    Scrub, reference, refusal, relative_path, side_folder, through_symlink,
};
use crate::memories::search::Folders;
use crate::memories::{Memory, Scope, writable};
use crate::platform::files::normpath;
use crate::yaml::Value;
use std::path::{Path, PathBuf};

const FORGOTTEN: &str = "forgotten";

/// The record on the other side of the move, and the project it lives in.
struct Other {
    memory: Memory,
    root: PathBuf,
}

/// `move.moved_project`: the project path part of a `moved_to` / `moved_from` value.
fn moved_project(reference_text: &str) -> &str {
    reference_text.rsplit_once('/').map_or("", |(path, _)| path)
}

/// `move._lexical_root`: the project a `moved_to` / `moved_from` value names, built without following symlinks.
fn lexical_root(here: &Path, reference_text: &str) -> PathBuf {
    normpath(&here.join(moved_project(reference_text)))
}

/// `os.path.commonpath` of two absolute paths.
fn common_path(a: &Path, b: &Path) -> PathBuf {
    a.components()
        .zip(b.components())
        .take_while(|(left, right)| left == right)
        .map(|(part, _)| part)
        .collect()
}

/// `move._is_source`: the source of a move; the copy, forgotten by an undo, also carries `moved_to`.
fn is_source(record: &Memory) -> bool {
    record.moved_to.is_some() && !(record.moved_from.is_some() && record.status == FORGOTTEN)
}

/// The answer Python gives to a `ValueError` of the undo: its message shown from the project, exit 2.
fn refused(call: &Call, here: &Path, message: String) -> Outcome {
    refusal(call.env, message, &[here])
}

/// `_other_side`: the record on the other side of the move `record` belongs to; the `Err` is the refusal or the
/// hand-over.
fn other_side(
    call: &Call,
    folders: &Folders,
    record: &Memory,
    here: &Path,
) -> Result<Other, Outcome> {
    let handle = &record.handle;
    let here_is_source = is_source(record);
    let named = [&record.moved_to, &record.moved_from]
        .into_iter()
        .flatten()
        .find(|text| !text.is_empty())
        .map_or("", String::as_str);
    if cfg!(windows) && named.contains([':', '\\']) {
        return defer_unported("a moved path in the form of Windows");
    }
    let root = lexical_root(here, named);
    let Some(shown) = relative_path(&root, here) else {
        return defer_unported("a project path that is not plain");
    };
    if through_symlink(&common_path(here, &root), &root) {
        let message = format!("the path to {shown} goes through a symlink: nothing changed");
        return Err(refused(call, here, message));
    }
    let reachable = folders
        .parents(here)
        .or_else(|_| defer_unported("a location Python resolves with side effects"))?
        .contains(&root)
        || folders
            .children(here)
            .or_else(|_| defer_unported("a location Python resolves with side effects"))?
            .iter()
            .any(|child| child.path == root);
    if !reachable {
        let message =
            format!("{shown} is not the parent or a registered child project: nothing changed");
        return Err(refused(call, here, message));
    }
    let unreachable = || {
        refused(
            call,
            here,
            format!("the other side, {shown}, is unreachable: nothing changed"),
        )
    };
    let Ok((folder, _)) = side_folder(folders, call.store, &root)? else {
        return Err(unreachable());
    };
    let other = load::read(&folder.join(format!("{handle}.md")), Scope::Project, handle);
    if other.error.is_some() {
        return Err(unreachable());
    }
    if !here_is_source && other.moved_to.is_none() {
        return Err(refuse(&format!(
            "m:{handle} was already restored: nothing to undo"
        )));
    }
    let named_back = if here_is_source {
        &other.moved_from
    } else {
        &other.moved_to
    };
    if reference(here, &root, handle).as_ref() != named_back.as_ref() {
        let message =
            format!("m:{handle} in {shown} does not belong to this move: nothing changed");
        return Err(refused(call, here, message));
    }
    Ok(Other {
        memory: other,
        root,
    })
}

/// `_require_last_hop`: the copy is still the live end of the move, else the refusal that says where it went.
fn require_last_hop(
    call: &Call,
    copy: (&Memory, &Path),
    source_root: &Path,
    here: &Path,
) -> Result<(), Outcome> {
    let (copy, copy_root) = copy;
    let handle = &copy.handle;
    if copy.status == "active" && copy.moved_to.is_none() {
        return Ok(());
    }
    let back = reference(source_root, copy_root, handle);
    if copy.status == FORGOTTEN
        && copy.superseded_by.as_deref() == Some(format!("m:{handle}").as_str())
        && copy.moved_to == back
    {
        return Ok(());
    }
    let Some(shown) = relative_path(copy_root, here) else {
        return defer_unported("a project path that is not plain");
    };
    let lives = if let Some(moved) = &copy.moved_to {
        match reference(&lexical_root(copy_root, moved), here, handle) {
            Some(lives) => lives,
            None => return defer_unported("a project path that is not plain"),
        }
    } else if let Some(by) = &copy.superseded_by {
        format!("{shown}/{by}")
    } else {
        format!("{shown}/m:{handle} (status {})", copy.status)
    };
    let message = format!(
        "m:{handle} was changed after the move and now lives at {lives}: undo that later change first, nothing changed"
    );
    Err(refused(call, here, message))
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

/// `log_before` and `update` of one side, on the memory the command names or on the other one. A failed write
/// ends the command with the OS message shown from the project, as `unmove` words it.
fn write(
    on_memory: bool,
    other: &Memory,
    changes: Vec<(String, Option<Value>)>,
    failure: Failure,
) -> Effect {
    if on_memory {
        Effect::Worded {
            action: "unmove",
            changes,
            failure,
        }
    } else {
        Effect::Other {
            record: Box::new(other.clone()),
            action: "unmove",
            changes,
            failure,
        }
    }
}

/// The undo, as `_restore_text` plans it for a record with `moved_to` or `moved_from`.
pub(super) fn plan(call: &Call, memory: &Memory) -> Result<Plan, Outcome> {
    let handle = &memory.handle;
    if memory.scope != Scope::Project {
        return defer_unported("the undo of the move of a global memory");
    }
    let unresolved = |_| Outcome::unported("a location Python resolves with side effects");
    let folders = Folders::new(call.env, call.sandboxed).map_err(unresolved)?;
    let Some(here) = folders.project_root(call.cwd, None).map_err(unresolved)? else {
        return Err(refuse(&format!("m:{handle} is not in a project")));
    };
    let own = folders.memory_folder(&here).map_err(unresolved)?;
    if memory.path.as_deref().and_then(Path::parent) != Some(own.as_path()) {
        return defer_unported("a memory outside the folder of its project");
    }
    let other = other_side(call, &folders, memory, &here)?;
    let here_is_source = is_source(memory);
    let copy = if here_is_source {
        &other.memory
    } else {
        memory
    };
    let (source_root, copy_root) = if here_is_source {
        (here.as_path(), other.root.as_path())
    } else {
        (other.root.as_path(), here.as_path())
    };
    require_last_hop(call, (copy, copy_root), source_root, &here)?;
    if writable(&other.memory).is_err() {
        return defer_unported("a record whose YAML this port does not write back");
    }
    let Some(back) = reference(source_root, copy_root, handle) else {
        return defer_unported("a project path that is not plain");
    };
    let Ok(home) = expand_user("~", call.env) else {
        return defer_unported("a home folder Python resolves differently");
    };
    let failure = || {
        Failure::Scrubbed(Scrub {
            roots: vec![here.clone(), other.root.clone()],
            home: home.clone(),
            start: here.clone(),
        })
    };
    let mut effects = Vec::new();
    if copy.status != FORGOTTEN {
        let changes = vec![
            ("status".to_owned(), Some(text(FORGOTTEN))),
            (
                "superseded_by".to_owned(),
                Some(text(&format!("m:{handle}"))),
            ),
            ("moved_to".to_owned(), Some(text(&back))),
        ];
        effects.push(write(!here_is_source, &other.memory, changes, failure()));
    }
    let changes = ["superseded_by", "moved_to", "moved_on"]
        .map(|key| (key.to_owned(), None))
        .into_iter()
        .collect::<Vec<_>>();
    let mut changes = changes;
    changes.insert(0, ("status".to_owned(), Some(text("active"))));
    effects.push(write(here_is_source, &other.memory, changes, failure()));
    Ok(Plan {
        effects,
        stderr: String::new(),
        notice: String::new(),
        lines: vec![format!(
            "m:{handle}\tmove undone: the source is active again, the copy is forgotten"
        )],
    })
}

#[cfg(test)]
mod tests {
    use super::moved_project;

    #[test]
    fn the_project_part_of_a_reference_is_what_precedes_its_last_slash() {
        assert_eq!(moved_project("../m:h"), "..");
        assert_eq!(moved_project("a/b/m:h"), "a/b");
        assert_eq!(moved_project("m:h"), "");
    }
}

// POSIX paths: on Windows they are not absolute
#[cfg(all(test, unix))]
mod unix_tests {
    use super::{common_path, lexical_root};
    use std::path::Path;

    #[test]
    fn a_reference_names_its_project_without_following_symlinks() {
        assert_eq!(
            lexical_root(Path::new("/h/ws/app"), "../../link/m:x"),
            Path::new("/h/link")
        );
        assert_eq!(lexical_root(Path::new("/h/ws"), "m:x"), Path::new("/h/ws"));
    }

    #[test]
    fn the_common_path_stops_at_the_last_shared_folder() {
        assert_eq!(
            common_path(Path::new("/h/ws/app"), Path::new("/h/link")),
            Path::new("/h")
        );
    }
}
