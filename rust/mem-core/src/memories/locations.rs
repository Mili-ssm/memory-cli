//! Where a project's memories live (`memories/locations.py`): the project root of a working folder and the memory
//! folder of a project, which is the store folder it is linked to or its own `.memory/`.
//!
//! Resolution only reads. Python also writes while it resolves (it records a link it found by remote in the registry,
//! drops a stale flag) and prints a line when it does; every such case is [`Refusal::Python`], so the caller hands
//! the command to Python and the write or the line happens there. Where Python raises `LinkUnreachableError`
//! (a project linked to a folder the store lacks, remotes git cannot read) the answer is [`Refusal::Unreachable`]:
//! a caller that Python keeps going there (a parent that is not usable) may do the same, any other hands over.

mod candidate;
mod git;
mod links;
pub mod register;
mod registry;
mod remote;

use crate::config::{Env, expand_user, resolve_store};
use crate::files::resolve;
pub use candidate::{LINK_REMOTES_FILE, link_candidate, slug_from};
use links::{find_by_remote, read_links};
use registry::read_registry;
pub(crate) use remote::{git_remotes, normalize_remote};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) use git::{common_dir, main_worktree, tracked_listing};
pub use links::Link;
pub use registry::{Entry, Invalid};

/// A case this port does not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Python would write or print while resolving, or reads something this port does not reproduce.
    Python(String),
    /// Python raises `LinkUnreachableError`.
    Unreachable,
}

fn python(reason: &str) -> Refusal {
    Refusal::Python(reason.to_owned())
}

type Found = Result<Option<Link>, Refusal>;

/// The resolver of one command: the environment, and what is read once (the registry, the store's links, the
/// answer for each project).
pub struct Locations<'a> {
    env: &'a Env,
    /// A sandboxed session (`MEM_SANDBOX=1`) links no project: every project keeps its own `.memory/`.
    sandboxed: bool,
    store: Option<PathBuf>,
    registry: OnceCell<Result<Vec<Entry>, Invalid>>,
    /// `None` when the store is not a folder.
    links: OnceCell<Option<Result<Vec<Link>, Refusal>>>,
    resolved: RefCell<HashMap<PathBuf, Found>>,
}

impl<'a> Locations<'a> {
    /// `sandboxed` is `MEM_SANDBOX=1` (`platform::sandbox::active`), passed by the command that reads the environment.
    ///
    /// # Errors
    /// [`Refusal::Python`] for a `~user` store path.
    pub fn new(env: &'a Env, sandboxed: bool) -> Result<Self, Refusal> {
        let store = resolve_store(None, env).map_err(|_| python("a ~user store path"))?;
        Ok(Self::with_store(env, sandboxed, store))
    }

    /// As [`Locations::new`] for the store a `--root` names (Python's `linked(project, env, store)`).
    #[must_use]
    pub fn with_store(env: &'a Env, sandboxed: bool, store: Option<PathBuf>) -> Self {
        Self {
            env,
            sandboxed,
            store,
            registry: OnceCell::new(),
            links: OnceCell::new(),
            resolved: RefCell::new(HashMap::new()),
        }
    }

    /// The registered projects, read once.
    ///
    /// # Errors
    /// [`Invalid`] when the registry cannot be used.
    pub fn registry(&self) -> Result<&[Entry], Invalid> {
        self.registry
            .get_or_init(|| read_registry(self.env))
            .as_deref()
            .map_err(|e| *e)
    }

    /// `_store_links`: `None` when the store is not a folder.
    fn links(&self) -> Result<Option<&[Link]>, Refusal> {
        let found = self.links.get_or_init(|| {
            let store = self.store.as_deref().filter(|s| s.is_dir())?;
            Some(read_links(store))
        });
        match found {
            None => Ok(None),
            Some(Ok(links)) => Ok(Some(links)),
            Some(Err(refusal)) => Err(refusal.clone()),
        }
    }

    /// Whether the store holds a link that still resolves: `_stored_link` can then name a project by a slug or an
    /// alias, which this port does not read.
    ///
    /// # Errors
    /// [`Refusal`] where the links cannot be read.
    pub fn has_live_links(&self) -> Result<bool, Refusal> {
        Ok(self
            .links()?
            .is_some_and(|links| links.iter().any(|l| !l.unlinked)))
    }

    /// `project_root`: `MEM_PROJECT`, else the main worktree of `cwd`.
    ///
    /// # Errors
    /// [`Refusal::Python`] for a `~user` or homeless path.
    pub fn project_root(
        &self,
        cwd: &Path,
        timeout: Option<Duration>,
    ) -> Result<Option<PathBuf>, Refusal> {
        if let Some(named) = self.env.get("MEM_PROJECT") {
            let path =
                expand_user(named, self.env).map_err(|_| python("a ~user or homeless path"))?;
            let absolute = std::path::absolute(&path).unwrap_or(path);
            return Ok(Some(resolve(&absolute)));
        }
        Ok(main_worktree(cwd, timeout))
    }

    /// `memory_folder`: the store folder the project is linked to, else `project/.memory`.
    ///
    /// # Errors
    /// [`Refusal`] as [`Locations::linked`].
    pub fn memory_folder(&self, project: &Path) -> Result<PathBuf, Refusal> {
        Ok(match self.linked(project)? {
            Some(link) => link.folder,
            None => project.join(super::PROJECT_DIR),
        })
    }

    /// `linked`: the link `project` resolves to, `None` for the local `.memory/`.
    ///
    /// # Errors
    /// [`Refusal::Python`] where Python would write or print, [`Refusal::Unreachable`] where it raises.
    pub fn linked(&self, project: &Path) -> Found {
        if let Some(known) = self.resolved.borrow().get(project) {
            return known.clone();
        }
        let answer = self.decide(project, &|| git_remotes(project, self.env));
        self.resolved
            .borrow_mut()
            .insert(project.to_owned(), answer.clone());
        answer
    }

    /// The order of `linked`: `MEM_SANDBOX`, `MEM_PROJECT_ID`, the registry's flag, the remotes against the store's
    /// links. `remotes_of` reads the repository's remotes (`None` when git cannot).
    fn decide(
        &self,
        project: &Path,
        remotes_of: &dyn Fn() -> Result<Option<Vec<String>>, Refusal>,
    ) -> Found {
        if self.sandboxed {
            return Ok(None);
        }
        let found = self.links()?;
        let live = found.is_some_and(|links| links.iter().any(|l| !l.unlinked));
        let registry = self
            .registry()
            .map_err(|_| python("a registry of projects that cannot be read"))?;
        let here = resolve(project).to_string_lossy().into_owned();
        let mut held = registry.iter().filter(|e| e.raw_path == here);
        let entry = held.next();
        if held.next().is_some() {
            return Err(python("a path registered under two names"));
        }
        let flagged = entry.and_then(Entry::slug);
        let wanted = self.env.get_exact("MEM_PROJECT_ID");
        let remotes = if wanted.is_some_and(|w| !w.is_empty()) || flagged.is_some() || live {
            remotes_of()?
        } else {
            Some(Vec::new())
        };
        if remotes.is_none() && (live || flagged.is_some()) {
            return Err(Refusal::Unreachable);
        }
        if let (Some(wanted), Some(remotes)) = (wanted, &remotes) {
            let link = if remotes.is_empty() {
                Some(named(wanted, found)?)
            } else {
                found.and_then(|links| links.iter().find(|l| l.slug == wanted))
            };
            if let Some(link) = link
                && shares_remote(link, remotes)
            {
                return Ok(live_of(link));
            }
        }
        if let Some(slug) = flagged {
            let link = named(slug, found)?;
            if !shares_remote(link, remotes.as_deref().unwrap_or_default()) {
                return Err(python("a registry flag the repository does not fit"));
            }
            if link.unlinked {
                return Err(python("a registry flag for an unlinked project"));
            }
            return Ok(Some(link.clone()));
        }
        let (Some(links), Some(remotes)) = (found, remotes) else {
            return Ok(None);
        };
        self.by_remote(entry, links, &remotes)
    }

    /// `_by_remote`: the live link one of the remotes names, `origin` first. Python records the match in the
    /// registry, so that is [`Refusal::Python`] unless it has no data folder to write to.
    fn by_remote(&self, entry: Option<&Entry>, links: &[Link], remotes: &[String]) -> Found {
        let writes = crate::config::data_dir(self.env).is_some();
        for remote in remotes {
            if let Some(link) = find_by_remote(links.iter().filter(|l| !l.unlinked), remote) {
                let recorded = entry.is_some_and(|e| e.slug() == Some(link.slug.as_str()));
                if writes && !recorded {
                    return Err(python("a link found by remote, which Python records"));
                }
                return Ok(Some(link.clone()));
            }
        }
        let tombstoned = remotes.iter().any(|r| find_by_remote(links, r).is_some());
        if tombstoned && writes && entry.is_some_and(|e| e.link.is_some()) {
            return Err(python("an unlinked mark that clears a registry flag"));
        }
        Ok(None)
    }
}

/// `_named`: the link whose slug is `slug`.
fn named<'l>(slug: &str, found: Option<&'l [Link]>) -> Result<&'l Link, Refusal> {
    found
        .and_then(|links| links.iter().find(|l| l.slug == slug))
        .ok_or(Refusal::Unreachable)
}

/// `_live`.
fn live_of(link: &Link) -> Option<Link> {
    (!link.unlinked).then(|| link.clone())
}

/// `shares_remote`: one of the repository's remotes is the link's, or neither has a remote.
fn shares_remote(link: &Link, remotes: &[String]) -> bool {
    if remotes.is_empty() && link.remotes.is_empty() {
        return true;
    }
    remotes.iter().any(|r| link.remotes.contains(r))
}

#[cfg(test)]
mod tests;
