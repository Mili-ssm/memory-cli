//! Which memory folders a search sees from a working folder (`memories/visible.py::search_lists` and what it calls:
//! `locations.project_root`, `memory_folder`, `memories_root`, `parents.find_parents`, `parent_labels`,
//! `children.find_children`).
//!
//! Where a project's memories live is `memories::locations`; a case it refuses (Python would write the registry or
//! print a line) is [`Unsupported`] and the caller hands the command to Python. So is every case where Python prints
//! a message about the resolution (a broken `workspace.toml`, a linked project whose folder cannot be reached).

use crate::config::{Env, account_home, config_dir, expand_user};
use crate::files::resolve;
use crate::files::{is_dir, is_file, is_link};
use crate::memories::locations::{Entry, Locations, Refusal, Resolved, main_worktree};
use crate::memories::outcome::refuse_unreachable;
use crate::memories::{Outcome, Unsupported};
use crate::platform::modes::owned_by_me;
use crate::platform::safe_io::{SafeIoError, read_bounded};
use crate::py::strip;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

const WORKSPACE_FILE: &str = "workspace.toml";
/// `project_file.MAX_BYTES`.
const MAX_SMALL_BYTES: u64 = 4 * 1024;
/// `parents.GIT_TIMEOUT`: per git call.
const GIT_TIMEOUT: Duration = Duration::from_secs(2);

/// A child project with a memory folder.
pub(crate) struct Child {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) folder: PathBuf,
}

/// A registered child project whose memory folder cannot be reached (`children._child` with a `problem`).
pub(crate) struct Unreachable {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) problem: String,
}

impl Unreachable {
    /// The line `load_child_memories` prints on standard error for a child it leaves out.
    pub(crate) fn skipped_line(&self) -> String {
        format!(
            "mem: the child {} is skipped: {}\n",
            self.name, self.problem
        )
    }
}

/// The resolver of one search: the environment and the locations it reads once.
pub(crate) struct Folders<'a> {
    env: &'a Env,
    /// A sandboxed session has no parents and no children (`find_parents`, `find_children`) and no links.
    sandboxed: bool,
    locations: Locations<'a>,
    /// The capture reads as Python's own code does, where a search hands a broken workspace to Python.
    capturing: bool,
}

/// The answer of a command that cannot tell which memory folders it works on: nothing is written.
pub(in crate::memories) fn unresolved(why: &Unsupported) -> Outcome {
    refuse_unreachable(&format!("cannot resolve the memory folders: {}", why.0))
}

/// A refusal of `memories::locations` as the caller's [`Unsupported`].
fn refused(refusal: Refusal) -> Unsupported {
    match refusal {
        Refusal::Python(reason) => Unsupported::new(reason),
        Refusal::Unreachable(_) => {
            Unsupported::new("a linked project whose folder cannot be reached")
        }
        Refusal::Records(_) => Unsupported::new("a link found by remote, which Python records"),
    }
}

impl<'a> Folders<'a> {
    pub(crate) fn new(env: &'a Env, sandboxed: bool) -> Result<Self, Unsupported> {
        Ok(Self {
            env,
            sandboxed,
            locations: Locations::new(env, sandboxed).map_err(refused)?,
            capturing: false,
        })
    }

    /// The resolver of the capture ([`Locations::capturing`]). A `workspace.toml` that cannot be used stops the
    /// walk up, as in Python, whose capture drops the line that says so.
    pub(crate) fn for_capture(
        env: &'a Env,
        sandboxed: bool,
        today: &str,
    ) -> Result<Self, Unsupported> {
        let mut folders = Self::new(env, sandboxed)?;
        folders.locations = folders.locations.capturing(today);
        folders.capturing = true;
        Ok(folders)
    }

    /// A `workspace.toml` that cannot be used: `parents` are not loaded.
    fn no_parents(&self, reason: &'static str) -> Result<bool, Unsupported> {
        if self.capturing {
            Ok(false)
        } else {
            Err(Unsupported::new(reason))
        }
    }

    /// `project_root`: `MEM_PROJECT`, else the main worktree of `cwd`.
    pub(crate) fn project_root(
        &self,
        cwd: &Path,
        timeout: Option<Duration>,
    ) -> Result<Option<PathBuf>, Unsupported> {
        self.locations.project_root(cwd, timeout).map_err(refused)
    }

    /// `memory_folder`: the store folder the project is linked to, else its `.memory/`.
    pub(crate) fn memory_folder(&self, project: &Path) -> Result<PathBuf, Unsupported> {
        self.locations.memory_folder(project).map_err(refused)
    }

    /// `memory_folder` where `LinkUnreachableError` ends the command: its text (Python prints `mem: <text>` and
    /// exits 1) for a linked project whose folder cannot be reached, as the inner `Err`.
    ///
    /// # Errors
    /// [`Unsupported`] for what this port leaves to Python, an unreachable link whose text it cannot word included.
    pub(crate) fn memory_folder_or_stop(
        &self,
        project: &Path,
    ) -> Result<Result<PathBuf, String>, Unsupported> {
        match self.locations.memory_folder(project) {
            Ok(folder) => Ok(Ok(folder)),
            Err(Refusal::Unreachable(Some(message))) => Ok(Err(message)),
            Err(refusal) => Err(refused(refusal)),
        }
    }

    /// [`Folders::memory_folder_or_stop`] for a command that makes the registry write of a link found by remote
    /// itself: the folder with that write left to the caller ([`Resolved::record`]).
    ///
    /// # Errors
    /// [`Unsupported`] for what this port leaves to Python, named as the resolver names it.
    pub(crate) fn resolved_or_stop(
        &self,
        project: &Path,
    ) -> Result<Result<Resolved, String>, Unsupported> {
        match self.locations.resolve_folder(project) {
            Ok(resolved) => Ok(Ok(resolved)),
            Err(Refusal::Unreachable(Some(message))) => Ok(Err(message)),
            Err(refusal) => Err(refused(refusal)),
        }
    }

    /// `memory_folder` where Python's `LinkUnreachableError` is an answer, not a stop: `None` for a linked project
    /// whose folder cannot be reached (the session start leaves that project out).
    pub(crate) fn reachable_memory_folder(
        &self,
        project: &Path,
    ) -> Result<Option<PathBuf>, Unsupported> {
        match self.locations.memory_folder(project) {
            Ok(folder) => Ok(Some(folder)),
            Err(Refusal::Unreachable(_)) => Ok(None),
            Err(refusal) => Err(refused(refusal)),
        }
    }

    /// The registered projects, in registry order.
    pub(crate) fn registry(&self) -> Result<&[Entry], Unsupported> {
        self.locations
            .registry()
            .map_err(|_| Unsupported::new("a registry of projects Python words itself"))
    }

    /// The memory folder of the project registered as `name`; `None` when no such project is registered.
    pub(crate) fn registered_folder(&self, name: &str) -> Result<Option<PathBuf>, Unsupported> {
        let registry = self
            .locations
            .registry()
            .map_err(|_| Unsupported::new("a registry of projects Python words itself"))?;
        registry
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| self.memory_folder(&entry.path))
            .transpose()
    }

    /// `memories_root`: `MEM_MEMORIES`, else the first non-blank line of the `memories` config file, else the
    /// writable store's `memories/`.
    pub(crate) fn memories_root(
        &self,
        store: Option<&Path>,
    ) -> Result<Option<PathBuf>, Unsupported> {
        let configured = || {
            let text = std::fs::read(config_dir(self.env)?.join("memories")).ok()?;
            let text = String::from_utf8(text).ok()?;
            text.lines()
                .map(strip)
                .find(|l| !l.is_empty())
                .map(str::to_owned)
        };
        let named = self
            .env
            .get("MEM_MEMORIES")
            .map(str::to_owned)
            .or_else(configured);
        if let Some(named) = named {
            if named == "~"
                || named.starts_with("~/")
                || (cfg!(windows) && named.starts_with("~\\"))
            {
                // Python falls back to the password database without `HOME`
                return expand_user(&named, self.env)
                    .map(Some)
                    .map_err(|_| Unsupported::new("no HOME"));
            }
            return Ok(Some(PathBuf::from(named)));
        }
        Ok(store
            .filter(|s| is_file(&s.join("mem-store.yaml")))
            .map(|s| s.join(crate::memories::GLOBAL_DIR)))
    }

    /// `_walks_up`: whether the walk goes on above `folder`, from the `workspace.toml` of its memory folder.
    fn walks_up(&self, folder: &Path) -> Result<bool, Unsupported> {
        let file = match self.locations.memory_folder(folder) {
            Ok(memory) => memory.join(WORKSPACE_FILE),
            Err(Refusal::Unreachable(_)) if self.capturing => return Ok(false),
            Err(refusal) => return Err(refused(refusal)),
        };
        let bytes = match read_bounded(&file, MAX_SMALL_BYTES, false) {
            Ok(bytes) => bytes,
            Err(SafeIoError::Io(e)) if e.kind() == ErrorKind::NotFound => return Ok(true),
            Err(_) => return self.no_parents("an unreadable workspace.toml"),
        };
        let Ok(text) = String::from_utf8(bytes) else {
            return self.no_parents("an unreadable workspace.toml");
        };
        let Ok(table) = text.parse::<toml::Table>() else {
            return self.no_parents("a broken workspace.toml");
        };
        match table.get("parents") {
            None => Ok(true),
            Some(toml::Value::Boolean(flag)) => Ok(*flag),
            Some(_) => self.no_parents("a workspace.toml with a bad `parents`"),
        }
    }

    /// `_usable_memory`: the memory folder is a real folder owned by the current user.
    fn usable_memory(&self, folder: &Path) -> Result<bool, Unsupported> {
        let memory = match self.locations.memory_folder(folder) {
            Ok(memory) => memory,
            Err(Refusal::Unreachable(_)) => return Ok(false), // Python: not usable, the walk goes on above
            Err(refusal) => return Err(refused(refusal)),
        };
        Ok(std::fs::symlink_metadata(&memory)
            .is_ok_and(|info| is_dir(&memory) && !is_link(&memory) && owned_by_me(&info)))
    }

    /// `find_parents`: the parent folders of the project found from `cwd`, nearest first.
    pub(crate) fn parents(&self, cwd: &Path) -> Result<Vec<PathBuf>, Unsupported> {
        if self.sandboxed {
            return Ok(Vec::new());
        }
        // `env.get("HOME") or Path.home()`
        let home = self
            .env
            .get("HOME")
            .map(PathBuf::from)
            .or_else(|| account_home(cfg!(windows), self.env))
            .ok_or_else(|| Unsupported::new("no home folder"))?;
        let home = resolve(&home);
        let Some(root) = self.project_root(cwd, Some(GIT_TIMEOUT))? else {
            return Ok(Vec::new());
        };
        let project = resolve(&root);
        if !below(&project, &home) {
            return Ok(Vec::new());
        }
        let mut found: Vec<PathBuf> = Vec::new();
        if !self.walks_up(&project)? {
            return Ok(found);
        }
        for folder in project.ancestors().skip(1) {
            if folder == home {
                break;
            }
            let mapped = through_main_worktree(folder);
            if mapped == project
                || found.contains(&mapped)
                || !below(&mapped, &home)
                || !self.usable_memory(&mapped)?
            {
                continue;
            }
            let goes_on = self.walks_up(&mapped)?;
            found.push(mapped);
            if !goes_on {
                break;
            }
        }
        Ok(found)
    }

    /// The paths of the registered projects (none when the registry cannot be read), as the registry holds them.
    pub(crate) fn registered_paths(&self) -> Vec<PathBuf> {
        self.locations
            .registry()
            .unwrap_or_default()
            .iter()
            .map(|entry| entry.path.clone())
            .collect()
    }

    /// `find_children`: the registered projects strictly inside `project` whose memory folder can be reached, by
    /// path.
    pub(crate) fn children(&self, project: &Path) -> Result<Vec<Child>, Unsupported> {
        Ok(self.children_and_unreachable(project)?.0)
    }

    /// [`Folders::children`] and, by path too, the linked children whose folder is missing or cannot be resolved:
    /// Python keeps each as a child with a problem, which a reader skips with a line on standard error.
    pub(crate) fn children_and_unreachable(
        &self,
        project: &Path,
    ) -> Result<(Vec<Child>, Vec<Unreachable>), Unsupported> {
        let (mut found, mut unreachable) = (Vec::new(), Vec::new());
        if self.sandboxed {
            return Ok((found, unreachable));
        }
        let root = resolve(project);
        for entry in self.locations.registry().unwrap_or_default() {
            if !below(&folded(&entry.path), &folded(&root)) || !is_dir(&entry.path) {
                continue;
            }
            let (name, path) = (entry.name.clone(), entry.path.clone());
            let problem = match self.locations.memory_folder(&path) {
                Ok(folder) if is_dir(&folder) => {
                    found.push(Child { name, path, folder });
                    continue;
                }
                // no `.memory/` of its own: not a child at all
                Ok(folder) if folder == path.join(".memory") => continue,
                Ok(folder) => format!("the linked folder {} is missing", folder.display()),
                Err(Refusal::Unreachable(message)) => {
                    message.unwrap_or_else(|| "its linked folder cannot be reached".to_owned())
                }
                Err(refusal) => return Err(refused(refusal)),
            };
            unreachable.push(Unreachable {
                name,
                path,
                problem,
            });
        }
        found.sort_by(|a, b| a.path.cmp(&b.path));
        unreachable.sort_by(|a, b| a.path.cmp(&b.path));
        Ok((found, unreachable))
    }
}

/// `path` as Python's `Path` equality sees it: without case on Windows.
fn folded(path: &Path) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_path_buf()
    }
}

/// `home in path.parents`.
fn below(path: &Path, home: &Path) -> bool {
    path.starts_with(home) && path != home
}

/// `_through_main_worktree`: `folder`, or the main worktree when it is the top of a linked one (`.git` is a file).
fn through_main_worktree(folder: &Path) -> PathBuf {
    if is_file(&folder.join(".git"))
        && let Some(main) = main_worktree(folder, Some(GIT_TIMEOUT))
    {
        return resolve(&main);
    }
    folder.to_owned()
}

fn parts(path: &Path) -> Vec<String> {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect()
}

/// `parent_labels`: `parent: <folder name>`; two folders with the same name get the shortest path tail that tells
/// them apart.
pub(crate) fn parent_labels(paths: &[PathBuf]) -> Vec<String> {
    let all: Vec<Vec<String>> = paths.iter().map(|p| parts(p)).collect();
    let names: Vec<Option<&std::ffi::OsStr>> = paths.iter().map(|p| p.file_name()).collect();
    all.iter()
        .enumerate()
        .map(|(i, own)| {
            let mut depth = 1;
            for n in 1..=own.len() {
                depth = n;
                let tail = &own[own.len() - n..];
                let clash = all.iter().enumerate().any(|(j, other)| {
                    j != i
                        && names[j] == names[i]
                        && other.len() >= n
                        && other[other.len() - n..] == *tail
                });
                if !clash {
                    break;
                }
            }
            format!("parent: {}", own[own.len() - depth..].join("/"))
        })
        .collect()
}

#[cfg(test)]
mod tests;
