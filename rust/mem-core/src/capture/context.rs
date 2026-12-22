//! What a capture window needs from the store (`recorded_lines`, `parent_claims` of `capture/prompt.py`, and the
//! reads of `capture/apply.py`): the project's memory folder, the global one, the parents and the lapsed lifetimes.
//! Reads only; a case Python would answer by writing is [`Unsupported`].

use super::prompt::{Recorded, parent_claims, recorded_lines};
use crate::config::{Env, resolve_store};
use crate::files::{resolve, store_hash};
use crate::memories::search::Folders;
use crate::memories::{Memory, Scope, Unsupported, lapsed_days, load_memories};
use crate::platform::files::temp_folder;
use crate::platform::sandbox;
use std::path::{Path, PathBuf};

/// The places of one project's memories.
#[derive(Debug)]
pub struct Places {
    pub project_folder: PathBuf,
    /// `None` without a global memory folder.
    pub global_folder: Option<PathBuf>,
    /// `project_key`: what a global sighting is counted under.
    pub project_key: String,
}

impl Places {
    #[must_use]
    pub fn global_memories(&self) -> Vec<Memory> {
        self.global_folder
            .as_deref()
            .map(|folder| load_memories(folder, Scope::Global))
            .unwrap_or_default()
    }

    #[must_use]
    pub fn project_memories(&self) -> Vec<Memory> {
        load_memories(&self.project_folder, Scope::Project)
    }
}

/// `recorded.txt` and its handles for `project`, and where its memories are. `today` is `YYYY-MM-DD`; `env` is the
/// caller's, with `MEM_PROJECT` naming the project.
///
/// # Errors
/// [`Unsupported`] for what this port cannot read: a linked project that cannot be reached, a store link or a remote
/// URL it does not read as Python does, a path that is no text, no home folder. The registry writes Python makes
/// while it resolves are made here.
pub fn gather(env: &Env, project: &Path, today: &str) -> Result<(Places, Recorded), Unsupported> {
    let folders = Folders::for_capture(env, sandbox::active(env), today)?;
    let store = resolve_store(None, env)
        .ok()
        .flatten()
        .filter(|s| s.is_dir());
    let resolved = resolve(project);
    let text = resolved
        .to_str()
        .ok_or_else(|| Unsupported::new("a project path that is not UTF-8"))?;
    let places = Places {
        project_folder: folders.memory_folder(project)?,
        global_folder: folders.memories_root(store.as_deref())?,
        project_key: store_hash(text),
    };
    let lapsed = |folder: Option<&Path>, scope| lapsed_days(env, store.as_deref(), folder, scope);
    let mut above = Vec::new();
    for parent in folders.parents(project)? {
        above.push(load_memories(
            &folders.memory_folder(&parent)?,
            Scope::Project,
        ));
    }
    let recorded = recorded_lines(
        &places.project_memories(),
        &places.global_memories(),
        &parent_claims(&above, today),
        today,
        lapsed(Some(&places.project_folder), Scope::Project),
        lapsed(None, Scope::Global),
    );
    Ok((places, recorded))
}

/// What the background capture finds for the folder a session worked in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Project {
    /// A project with a memory folder.
    Ready(PathBuf),
    /// The project is linked to a memory folder that cannot be reached.
    Unreachable,
    /// No project, or one without a memory folder.
    NoMemoryFolder,
}

/// The project of `cwd` (`records.project_root` of the resolved folder) and whether it can be captured into.
///
/// # Errors
/// [`Unsupported`] for what this port leaves to Python.
pub fn capture_project(env: &Env, cwd: &Path, today: &str) -> Result<Project, Unsupported> {
    let folders = Folders::for_capture(env, sandbox::active(env), today)?;
    let Some(project) = folders.project_root(&resolve(cwd), None)? else {
        return Ok(Project::NoMemoryFolder);
    };
    Ok(match folders.reachable_memory_folder(&project)? {
        None => Project::Unreachable,
        Some(folder) if folder.is_dir() => Project::Ready(project),
        Some(_) => Project::NoMemoryFolder,
    })
}

/// `under_temp`: whether `path` is under a temporary folder, where a trial copy of a project is not a second
/// project. Never with `MEM_COUNT_TEMP_PROJECTS=1` (the tests).
#[must_use]
pub fn under_temp(env: &Env, path: &Path) -> bool {
    if env.get("MEM_COUNT_TEMP_PROJECTS") == Some("1") {
        return false;
    }
    let here = resolve(path);
    [temp_folder(env), "/tmp".into(), "/var/tmp".into()]
        .iter()
        .any(|root| here.starts_with(resolve(root)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::under_temp;
    use crate::config::Env;

    #[test]
    fn only_the_folder_gettempdir_picks_counts_beside_tmp() {
        // outside /tmp: beside the crate
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).expect("temp dir");
        let (first, second) = (root.path().join("a"), root.path().join("b"));
        std::fs::create_dir(&first).expect("first");
        std::fs::create_dir(&second).expect("second");
        let (a, b) = (
            first.to_str().expect("text"),
            second.to_str().expect("text"),
        );
        let env = Env::from_pairs([("TMPDIR", a), ("TEMP", b)]);
        assert!(under_temp(&env, &first) && !under_temp(&env, &second));
        // a name that is no usable folder is passed over
        let env = Env::from_pairs([("TMPDIR", "/nonexistent-temp"), ("TEMP", b)]);
        assert!(under_temp(&env, &second) && under_temp(&env, std::path::Path::new("/var/tmp/x")));
    }
}
