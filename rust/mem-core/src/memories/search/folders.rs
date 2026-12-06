//! Which memory folders a search sees from a working folder (`memories/visible.py::search_lists` and what it calls:
//! `locations.project_root`, `memory_folder`, `memories_root`, `parents.find_parents`, `parent_labels`,
//! `children.find_children`).
//!
//! A project linked into a store (`MEM_PROJECT_ID`, a `link:` in the registry, a folder under `<store>/projects`)
//! needs the link rules and git remotes, which are not ported: such a call is [`Unsupported`] and the caller hands it
//! to Python. So is every case where Python prints a message about the resolution (a broken `workspace.toml`).

use super::Unsupported;
use crate::config::{Env, config_dir, data_dir, resolve_store};
use crate::files::{is_dir, is_file, is_link};
use crate::platform::executables::program;
use crate::platform::modes::owned_by_me;
use crate::platform::safe_io::{SafeIoError, read_bounded};
use crate::py::strip;
use crate::usage::resolve;
use std::cell::OnceCell;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const REGISTRY_FILE: &str = "projects.json";
const WORKSPACE_FILE: &str = "workspace.toml";
const PROJECTS_DIR: &str = "projects";
/// `project_file.MAX_BYTES`.
const MAX_SMALL_BYTES: u64 = 4 * 1024;
/// `parents.GIT_TIMEOUT`: per git call.
const GIT_TIMEOUT: Duration = Duration::from_secs(2);

fn unsupported(reason: &str) -> Unsupported {
    Unsupported(reason.to_owned())
}

/// The stdout of `git -C cwd args...` when it succeeds with UTF-8 output; `None` on any failure or timeout.
fn git(cwd: &Path, args: &[&str], timeout: Option<Duration>) -> Option<String> {
    let mut child = Command::new(program("git", None, false).ok()?)
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        out.read_to_end(&mut bytes).ok().map(|_| bytes)
    });
    let deadline = timeout.map(|t| Instant::now() + t);
    let status = loop {
        match child.try_wait().ok()? {
            Some(status) => break status,
            None if deadline.is_some_and(|d| Instant::now() >= d) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => thread::sleep(Duration::from_millis(1)),
        }
    };
    let bytes = reader.join().ok()??;
    status
        .success()
        .then(|| String::from_utf8(bytes).ok())
        .flatten()
}

/// `_toplevel`.
fn toplevel(cwd: &Path, timeout: Option<Duration>) -> Option<PathBuf> {
    let out = git(cwd, &["rev-parse", "--show-toplevel"], timeout)?;
    let line = strip(&out);
    (!line.is_empty()).then(|| PathBuf::from(line))
}

/// `_main_worktree`: the first worktree git lists (its folder, even for a submodule).
fn main_worktree(cwd: &Path, timeout: Option<Duration>) -> Option<PathBuf> {
    let out = git(cwd, &["worktree", "list", "--porcelain"], timeout)?;
    let first = out.lines().find_map(|l| l.strip_prefix("worktree "))?;
    let first = PathBuf::from(first);
    if first.join(".git").exists() {
        Some(first)
    } else {
        toplevel(cwd, timeout)
    }
}

/// `Path(raw).expanduser()` for `~` and `~/rest`.
fn expanduser(raw: &str, env: &Env) -> Result<PathBuf, Unsupported> {
    let Some(rest) = raw.strip_prefix('~') else {
        return Ok(PathBuf::from(raw));
    };
    if !(rest.is_empty() || rest.starts_with('/')) {
        return Err(unsupported("a ~user path"));
    }
    let home = env.get("HOME").ok_or_else(|| unsupported("no HOME"))?;
    Ok(under(home, rest.trim_start_matches('/')))
}

/// `Path(base) / rest`: `base` itself for an empty `rest`.
fn under(base: &str, rest: &str) -> PathBuf {
    if rest.is_empty() {
        PathBuf::from(base)
    } else {
        Path::new(base).join(rest)
    }
}

/// A registered project: its name and the path as the registry holds it.
pub(super) struct Entry {
    pub(super) name: String,
    pub(super) path: PathBuf,
    link: Option<String>,
}

/// A child project with a memory folder.
pub(super) struct Child {
    pub(super) name: String,
    pub(super) path: PathBuf,
    pub(super) folder: PathBuf,
}

/// The resolver of one search: the environment, and what is read once (the registry, the store's links).
pub(super) struct Folders<'a> {
    env: &'a Env,
    store: Option<PathBuf>,
    registry: OnceCell<Option<Vec<Entry>>>,
}

impl<'a> Folders<'a> {
    pub(super) fn new(env: &'a Env) -> Result<Self, Unsupported> {
        let store = resolve_store(None, env).map_err(|_| unsupported("a ~user store path"))?;
        Ok(Self {
            env,
            store,
            registry: OnceCell::new(),
        })
    }

    /// `read_registry`: `None` when the file is missing or unusable.
    fn registry(&self) -> Option<&[Entry]> {
        self.registry
            .get_or_init(|| {
                let text = std::fs::read_to_string(data_dir(self.env)?.join(REGISTRY_FILE)).ok()?;
                let serde_json::Value::Object(map) = serde_json::from_str(&text).ok()? else {
                    return None;
                };
                map.into_iter()
                    .map(|(name, v)| {
                        let path = v.get("path")?.as_str()?.to_owned();
                        let link = v.get("link").and_then(|l| l.as_str()).map(str::to_owned);
                        Some(Entry {
                            name,
                            path: PathBuf::from(path),
                            link,
                        })
                    })
                    .collect()
            })
            .as_deref()
    }

    /// `project_root`: `MEM_PROJECT`, else the main worktree of `cwd`.
    pub(super) fn project_root(
        &self,
        cwd: &Path,
        timeout: Option<Duration>,
    ) -> Result<Option<PathBuf>, Unsupported> {
        if let Some(named) = self.env.get("MEM_PROJECT") {
            return Ok(Some(resolve(&absolute(&expanduser(named, self.env)?))));
        }
        Ok(main_worktree(cwd, timeout))
    }

    /// `memory_folder`: the project's `.memory/`, unless the project may be linked into the store.
    pub(super) fn memory_folder(&self, project: &Path) -> Result<PathBuf, Unsupported> {
        let local = project.join(crate::memories::PROJECT_DIR);
        if self.env.get("MEM_SANDBOX") == Some("1") {
            return Ok(local);
        }
        let linked_store = self.store.as_ref().is_some_and(|s| {
            is_dir(s)
                && match std::fs::read_dir(s.join(PROJECTS_DIR)) {
                    Err(e) => e.kind() != ErrorKind::NotFound,
                    Ok(entries) => entries.flatten().any(|e| is_dir(&e.path())),
                }
        });
        let here = resolve(project);
        let flagged = self.registry().is_some_and(|entries| {
            entries
                .iter()
                .any(|e| e.path == here && e.link.as_deref().is_some_and(|l| !l.is_empty()))
        });
        if self.env.get("MEM_PROJECT_ID").is_some() || linked_store || flagged {
            return Err(unsupported("a project linked into the store"));
        }
        Ok(local)
    }

    /// `memories_root`: `MEM_MEMORIES`, else the first non-blank line of the `memories` config file, else the
    /// writable store's `memories/`.
    pub(super) fn memories_root(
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
            if named == "~" || named.starts_with("~/") {
                let home = self.env.get("HOME").ok_or_else(|| unsupported("no HOME"))?;
                return Ok(Some(under(home, named.get(2..).unwrap_or_default())));
            }
            return Ok(Some(PathBuf::from(named)));
        }
        Ok(store
            .filter(|s| is_file(&s.join("mem-store.yaml")))
            .map(|s| s.join(crate::memories::GLOBAL_DIR)))
    }

    /// `_walks_up`: whether the walk goes on above `folder`, from the `workspace.toml` of its memory folder.
    fn walks_up(&self, folder: &Path) -> Result<bool, Unsupported> {
        let file = self.memory_folder(folder)?.join(WORKSPACE_FILE);
        let bytes = match read_bounded(&file, MAX_SMALL_BYTES, false) {
            Ok(bytes) => bytes,
            Err(SafeIoError::Io(e)) if e.kind() == ErrorKind::NotFound => return Ok(true),
            Err(_) => return Err(unsupported("an unreadable workspace.toml")),
        };
        let text =
            String::from_utf8(bytes).map_err(|_| unsupported("an unreadable workspace.toml"))?;
        let table: toml::Table = text
            .parse()
            .map_err(|_| unsupported("a broken workspace.toml"))?;
        match table.get("parents") {
            None => Ok(true),
            Some(toml::Value::Boolean(flag)) => Ok(*flag),
            Some(_) => Err(unsupported("a workspace.toml with a bad `parents`")),
        }
    }

    /// `_usable_memory`: the memory folder is a real folder owned by the current user.
    fn usable_memory(&self, folder: &Path) -> Result<bool, Unsupported> {
        let memory = self.memory_folder(folder)?;
        Ok(std::fs::symlink_metadata(&memory)
            .is_ok_and(|info| is_dir(&memory) && !is_link(&memory) && owned_by_me(&info)))
    }

    /// `find_parents`: the parent folders of the project found from `cwd`, nearest first.
    pub(super) fn parents(&self, cwd: &Path) -> Result<Vec<PathBuf>, Unsupported> {
        if self.env.get("MEM_SANDBOX") == Some("1") {
            return Ok(Vec::new());
        }
        let home = self.env.get("HOME").ok_or_else(|| unsupported("no HOME"))?;
        let home = resolve(Path::new(home));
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

    /// `find_children`: the registered projects strictly inside `project` that have a memory folder, by path.
    pub(super) fn children(&self, project: &Path) -> Result<Vec<Child>, Unsupported> {
        if self.env.get("MEM_SANDBOX") == Some("1") {
            return Ok(Vec::new());
        }
        let root = resolve(project);
        let mut found = Vec::new();
        for entry in self.registry().unwrap_or_default() {
            if !entry.path.starts_with(&root) || entry.path == root || !is_dir(&entry.path) {
                continue;
            }
            let folder = self.memory_folder(&entry.path)?;
            if is_dir(&folder) {
                found.push(Child {
                    name: entry.name.clone(),
                    path: entry.path.clone(),
                    folder,
                });
            }
        }
        found.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(found)
    }
}

/// `home in path.parents`.
fn below(path: &Path, home: &Path) -> bool {
    path.starts_with(home) && path != home
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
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
pub(super) fn parent_labels(paths: &[PathBuf]) -> Vec<String> {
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
