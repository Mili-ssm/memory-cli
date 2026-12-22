//! Where the lessons come from (`run.py::_read_world`, `decide.collect`): the registry, the folders of each counted
//! project and of the global scope.

use super::ask::StopError;
use crate::driver::paths::global_memories;
use mem_core::config::{self, Env};
use mem_core::corroborate::{Lesson, Project, ProjectMemories, collect, counted_projects};
use mem_core::files::resolve;
use mem_core::memories::background::{lapsed_days, sighting_key, tracked_handles};
use mem_core::memories::locations::Locations;
use mem_core::memories::{PROJECT_DIR, Scope, load_memories};
use mem_core::platform::sandbox;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(super) struct World<'a> {
    env: &'a Env,
    registry: Vec<PathBuf>,
    pub global: Option<PathBuf>,
    today: String,
}

fn unreadable(detail: &str) -> StopError {
    StopError {
        short: "registry unreadable",
        detail: format!("registry: {detail}"),
    }
}

fn locations(env: &Env) -> Result<Locations<'_>, StopError> {
    Locations::new(env, sandbox::active(env)).map_err(|_| unreadable("a ~user store path"))
}

/// `under_temp`: a trial copy of a project under a temporary folder is not a second project.
fn under_temp(env: &Env, path: &Path) -> bool {
    if env.get("MEM_COUNT_TEMP_PROJECTS") == Some("1") {
        return false;
    }
    let named = ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(|name| env.get(name))
        .map(PathBuf::from)
        .find(|folder| folder.is_dir());
    let here = resolve(path);
    [
        named.unwrap_or_else(std::env::temp_dir),
        PathBuf::from("/tmp"),
        PathBuf::from("/var/tmp"),
    ]
    .iter()
    .any(|root| here.starts_with(resolve(root)))
}

impl<'a> World<'a> {
    pub(super) fn read(env: &'a Env) -> Result<Self, StopError> {
        let registry = locations(env)?
            .registry()
            .map_err(|_| unreadable("projects.json cannot be read or has an unexpected shape"))?
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        Ok(Self {
            env,
            registry,
            global: global_memories(env),
            today: config::today(env),
        })
    }

    /// The lessons as the files hold them now. A project whose memory folder cannot be told is skipped, with a line
    /// for `log`.
    pub(super) fn collect(&self, log: &dyn Fn(&str)) -> Result<Vec<Lesson>, StopError> {
        let found = locations(self.env)?;
        let mut folders: HashMap<PathBuf, PathBuf> = HashMap::new();
        let counted = counted_projects(
            self.registry.iter().map(PathBuf::as_path),
            |path| under_temp(self.env, path),
            |path| {
                if !path.is_dir() {
                    return None;
                }
                let resolved = match found.resolve_folder(path) {
                    Ok(resolved) => resolved,
                    Err(refusal) => {
                        log(&format!("project skipped: {}: {refusal:?}", path.display()));
                        return None;
                    }
                };
                resolved.record(self.env, &self.today);
                let folder = resolved.folder;
                folder.is_dir().then(|| {
                    folders.insert(path.to_owned(), folder.clone());
                    resolve(&folder)
                })
            },
        );
        let projects: Vec<ProjectMemories> = counted
            .into_iter()
            .filter_map(|path| {
                let folder = folders.get(&path)?;
                Some(ProjectMemories {
                    lapsed: lapsed_days(self.env, Some(folder), Scope::Project),
                    tracked: tracked_handles(&path, *folder == path.join(PROJECT_DIR)),
                    memories: load_memories(folder, Scope::Project),
                    project: Project {
                        key: sighting_key(&path),
                        path,
                    },
                })
            })
            .collect();
        let global = self
            .global
            .as_deref()
            .map(|folder| load_memories(folder, Scope::Global))
            .unwrap_or_default();
        Ok(collect(
            &projects,
            global,
            &self.today,
            lapsed_days(self.env, None, Scope::Global),
        ))
    }
}
