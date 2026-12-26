//! What the passes look at (`run.py::_read_world`, `_fill_world`): the counted projects, the global memories folder and
//! the registry's name of each project. Memories are read when asked, so a caller sees what it wrote.

use crate::driver::Step;
use crate::driver::env::global_memories;
use mem_core::config::Env;
use mem_core::corroborate::{Lesson, Project, ProjectMemories, collect, counted_projects};
use mem_core::files::resolve;
use mem_core::memories::background::{lapsed_days, sighting_key};
use mem_core::memories::locations::{Entry, Locations};
use mem_core::memories::search::{Marks, marks_at_start};
use mem_core::memories::{Memory, Scope, load_memories};
use mem_core::platform::files::can_write;
use mem_core::py::PyError;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

const MEMORY_DIR: &str = ".memory";

#[derive(Debug)]
pub struct World {
    /// The counted projects, sorted: the n-th is `p<n>` in a lesson's id.
    pub projects: Vec<PathBuf>,
    /// The folder of the global memories.
    pub global: Option<PathBuf>,
    /// The registry's name of each project path.
    pub names: HashMap<PathBuf, String>,
    /// The memory folder of each counted project.
    folders: HashMap<PathBuf, PathBuf>,
}

/// `str(Path(raw))`: no `.` parts, no doubled or trailing separator.
fn as_path(raw: &Path) -> PathBuf {
    raw.components()
        .filter(|part| !matches!(part, Component::CurDir))
        .collect()
}

/// `under_temp`: `path` is under `/tmp`, `/var/tmp` or the folder `gettempdir()` gives, unless
/// `MEM_COUNT_TEMP_PROJECTS` is `1`.
fn under_temp(env: &Env, path: &Path) -> bool {
    if env.get("MEM_COUNT_TEMP_PROJECTS") == Some("1") {
        return false;
    }
    let named = ["TMPDIR", "TEMP", "TMP"]
        .iter()
        .filter_map(|name| env.get(name).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .find(|folder| folder.is_dir() && can_write(folder))
        .unwrap_or_else(std::env::temp_dir);
    let here = resolve(path);
    [named, PathBuf::from("/tmp"), PathBuf::from("/var/tmp")]
        .iter()
        .any(|root| here.starts_with(resolve(root)))
}

/// The registry as read once; each count looks at the folders anew.
pub(super) struct Registry {
    paths: Vec<PathBuf>,
    names: HashMap<PathBuf, String>,
}

impl Registry {
    /// # Errors
    /// What is wrong with the registry.
    pub(super) fn read(env: &Env, sandboxed: bool) -> Result<Self, &'static str> {
        let locations = locations(env, sandboxed)?;
        let entries = locations
            .registry()
            .map_err(|_| "projects.json cannot be read or has an unexpected shape")?;
        Ok(Self {
            paths: entries.iter().map(|entry| entry.path.clone()).collect(),
            names: names(entries),
        })
    }

    /// The world now. `today` is the ISO date a recorded link gets; `log` gets a line for each project whose memory
    /// folder cannot be told, which is left out.
    ///
    /// # Errors
    /// What is wrong with the store.
    pub(super) fn count(
        &self,
        env: &Env,
        sandboxed: bool,
        today: &str,
        log: &dyn Fn(&str),
    ) -> Result<World, &'static str> {
        let locations = locations(env, sandboxed)?;
        let mut folders = HashMap::new();
        let projects = counted_projects(
            self.paths.iter().map(PathBuf::as_path),
            |path| under_temp(env, path),
            |path| {
                if !path.is_dir() {
                    return None;
                }
                let folder = folder_of(&locations, env, today, path, log).filter(|f| f.is_dir())?;
                let real = resolve(&folder);
                folders.insert(path.to_owned(), folder);
                Some(real)
            },
        );
        folders.retain(|path, _| projects.contains(path));
        Ok(World {
            names: self.names.clone(),
            global: global_memories(env),
            projects,
            folders,
        })
    }
}

fn locations(env: &Env, sandboxed: bool) -> Result<Locations<'_>, &'static str> {
    Locations::new(env, sandboxed).map_err(|_| "a ~user store path")
}

fn names(registry: &[Entry]) -> HashMap<PathBuf, String> {
    let mut sorted: Vec<&Entry> = registry.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = HashMap::new();
    for entry in sorted {
        out.entry(as_path(&entry.path))
            .or_insert_with(|| entry.name.clone());
    }
    out
}

/// The memory folder of `project`, recording a link found by remote as Python does; `None` for a linked folder that
/// cannot be reached or resolved here.
fn folder_of(
    locations: &Locations<'_>,
    env: &Env,
    today: &str,
    project: &Path,
    log: &dyn Fn(&str),
) -> Option<PathBuf> {
    let found = match locations.resolve_folder(project) {
        Ok(found) => found,
        Err(refusal) => {
            log(&format!(
                "project skipped: {}: {refusal:?}",
                project.display()
            ));
            return None;
        }
    };
    // best effort, as Python: an unrecorded link is found again by the next run
    found.record(env, today);
    Some(found.folder)
}

impl World {
    /// `sandboxed` is `MEM_SANDBOX=1`, `today` the ISO date a recorded link gets.
    ///
    /// # Errors
    /// `ValueError` when the registry cannot be read.
    pub fn read(env: &Env, sandboxed: bool, today: &str) -> Result<Self, PyError> {
        Registry::read(env, sandboxed)
            .and_then(|registry| registry.count(env, sandboxed, today, &|_| {}))
            .map_err(|_| PyError::new("ValueError", "the registry cannot be read"))
    }

    /// Each project's memories now, without those its repository commits.
    #[must_use]
    pub fn project_memories(&self) -> Vec<ProjectMemories> {
        self.loaded(|_| None) // only `collect` reads the `lapsed` lifetime
    }

    /// The lessons as the files hold them now (`decide.collect`).
    pub(super) fn lessons(&self, env: &Env, today: &str) -> Vec<Lesson> {
        let projects = self.loaded(|folder| lapsed_days(env, Some(folder), Scope::Project));
        collect(
            &projects,
            self.global_memories(),
            today,
            lapsed_days(env, None, Scope::Global),
        )
    }

    fn loaded(&self, lapsed: impl Fn(&Path) -> Option<i64>) -> Vec<ProjectMemories> {
        self.projects
            .iter()
            .filter_map(|path| Some((path, self.folders.get(path)?)))
            .map(|(path, folder)| {
                let in_repository = *folder == path.join(MEMORY_DIR);
                let tracked = match marks_at_start(path, in_repository) {
                    Marks::None => Some(HashSet::new()),
                    Marks::Handles(handles) => Some(handles),
                    Marks::All => None,
                };
                ProjectMemories {
                    project: Project {
                        path: path.clone(),
                        key: sighting_key(path),
                    },
                    lapsed: lapsed(folder),
                    tracked,
                    memories: load_memories(folder, Scope::Project),
                }
            })
            .collect()
    }

    /// The global memories now.
    #[must_use]
    pub fn global_memories(&self) -> Vec<Memory> {
        self.global
            .as_deref()
            .map(|folder| load_memories(folder, Scope::Global))
            .unwrap_or_default()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::World;
    use mem_core::config::Env;
    use std::fs;

    #[test]
    fn the_projects_that_count_their_names_and_the_memories_read_at_each_call() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let root = dir.path().canonicalize().expect("resolved");
        let text = root.to_str().expect("UTF-8");
        for folder in ["data", "gmem", "alpha/.memory", "bare"] {
            fs::create_dir_all(root.join(folder)).expect("folder");
        }
        let registry = format!(
            r#"{{"b": {{"path": "{text}/alpha/"}}, "a": {{"path": "{text}/alpha"}}, "c": {{"path": "{text}/bare"}}, "d": {{"path": "{text}/gone"}}}}"#
        );
        fs::write(root.join("data/projects.json"), registry).expect("registry");
        let record =
            "---\nkind: lesson\nclaim: One.\ncreated: '2026-11-01'\norigin: transcript\n---\n";
        let vars = |temp: &str| {
            Env::from_pairs(
                [
                    ("MEM_DATA", format!("{text}/data")),
                    ("MEM_MEMORIES", format!("{text}/gmem")),
                    ("HOME", text.to_owned()),
                    ("MEM_COUNT_TEMP_PROJECTS", temp.to_owned()),
                ]
                .iter()
                .map(|(k, v)| (*k, v.as_str())),
            )
        };
        let world = World::read(&vars("1"), false, "2026-12-18").expect("read");
        assert_eq!(world.projects, [root.join("alpha")]);
        assert_eq!(world.names[&root.join("alpha")], "a");
        assert_eq!(world.global_memories().len(), 0);
        fs::write(root.join("alpha/.memory/x.md"), record).expect("record");
        fs::write(root.join("gmem/y.md"), record).expect("record");
        let found = world.project_memories();
        assert_eq!(found[0].repository_free().count(), 1);
        assert_eq!(world.global_memories().len(), 1);
        let temporary = World::read(&vars(""), false, "2026-12-18").expect("read");
        assert_eq!(
            temporary.projects.len(),
            0,
            "a temporary folder holds no project"
        );
        // `.memory` with its own `.git` is never read, with or without a repository around it
        assert_eq!(world.lessons(&vars("1"), "2026-12-18").len(), 2);
        fs::create_dir(root.join("alpha/.memory/.git")).expect("folder");
        assert_eq!(world.lessons(&vars("1"), "2026-12-18").len(), 1);
        fs::write(root.join("data/projects.json"), "[").expect("registry");
        assert_eq!(
            World::read(&vars("1"), false, "2026-12-18")
                .map_err(|e| e.name)
                .err(),
            Some("ValueError")
        );
    }
}
