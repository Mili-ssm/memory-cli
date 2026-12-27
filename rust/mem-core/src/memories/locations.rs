//! Where a project's memories live (`memories/locations.py`): the project root of a working folder and the memory
//! folder of a project, which is the store folder it is linked to or its own `.memory/`.
//!
//! Resolution writes what Python writes while it resolves: a link found by remote is recorded in the registry and a
//! flag that no longer fits is cleared, with a line on standard error. Where Python raises `LinkUnreachableError`
//! (a project linked to a folder the store lacks, remotes git cannot read, a registry that cannot be read over live
//! links) the answer is [`Refusal::Unreachable`].

mod candidate;
mod git;
mod links;
pub mod register;
mod registry;
mod remote;

use crate::config::{self, Env, expand_user, resolve_store};
use crate::files::resolve;
pub use candidate::{LINK_REMOTES_FILE, link_candidate, slug_from};
use links::{find_by_remote, read_links_checked};
use registry::read_registry;
pub(crate) use remote::{git_remotes, normalize_remote};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) use git::{common_dir, git_path, main_worktree, tracked_listing};
pub use links::Link;
pub use registry::{Entry, Invalid};

/// Why a project has no memory folder to answer with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A path this process cannot resolve (`~user`, no home); the text names it.
    Python(String),
    /// Python raises `LinkUnreachableError`; the text a command prints as `mem: <text>`.
    Unreachable(Option<String>),
    /// The project resolves to this link, found by remote, and the registry does not hold it yet: only
    /// [`Locations::unrecorded`] answers this, its caller makes the write.
    Records(Link),
}

fn python(reason: &str) -> Refusal {
    Refusal::Python(reason.to_owned())
}

fn unreachable(message: String) -> Refusal {
    Refusal::Unreachable(Some(message))
}

type Found = Result<Option<Link>, Refusal>;

/// The links of the store and whether Python reads them with no problem (`None`: this port cannot tell).
type Checked = Result<(Vec<Link>, Option<bool>), Refusal>;

/// The resolver of one command: the environment, and what is read once (the registry, the store's links, the
/// answer for each project).
pub struct Locations<'a> {
    env: &'a Env,
    /// A sandboxed session (`MEM_SANDBOX=1`) links no project: every project keeps its own `.memory/`.
    sandboxed: bool,
    store: Option<PathBuf>,
    registry: OnceCell<Result<Vec<Entry>, Invalid>>,
    /// `None` when the store is not a folder; else its links and whether Python reads them with no problem.
    links: OnceCell<Option<Checked>>,
    resolved: RefCell<HashMap<PathBuf, Found>>,
    /// The day the capture names for the registry writes; the local day otherwise ([`Locations::capturing`]).
    capture: Option<String>,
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
            capture: None,
        }
    }

    /// The day written into the registry is the one the capture was started with.
    #[must_use]
    pub(crate) fn capturing(mut self, today: &str) -> Self {
        self.capture = Some(today.to_owned());
        self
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
    pub(crate) fn links(&self) -> Result<Option<&[Link]>, Refusal> {
        let found = self.links.get_or_init(|| {
            let store = self.store.as_deref().filter(|s| s.is_dir())?;
            Some(read_links_checked(store))
        });
        match found {
            None => Ok(None),
            Some(Ok((links, _))) => Ok(Some(links)),
            Some(Err(refusal)) => Err(refusal.clone()),
        }
    }

    /// Whether a live link of the store has `name` as its slug or an alias (`_stored_link`).
    ///
    /// # Errors
    /// [`Refusal`] where the links cannot be read.
    pub(crate) fn linked_name(&self, name: &str) -> Result<bool, Refusal> {
        let Some(store) = self.store.as_deref().filter(|s| s.is_dir()) else {
            return Ok(false);
        };
        super::project_link::stored_folder(store, name)
            .map(|folder| folder.is_some())
            .map_err(|()| python("the links of the store cannot be read"))
    }

    /// Whether the store holds a link of any kind, a tombstone included (`read_links` finds one).
    ///
    /// # Errors
    /// [`Refusal`] where the links cannot be read.
    pub fn has_links(&self) -> Result<bool, Refusal> {
        Ok(self.links()?.is_some_and(|links| !links.is_empty()))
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

    /// `memory_folder` for a caller that makes the registry write Python makes on the way: a link found by remote
    /// is the folder it names, with the recording left to [`Resolved::record`] (the caller makes it once its last
    /// reason to hand the command over is behind it).
    ///
    /// # Errors
    /// [`Refusal`] as [`Locations::linked`], except [`Refusal::Records`].
    pub fn resolve_folder(&self, project: &Path) -> Result<Resolved, Refusal> {
        match self
            .unrecorded(project)
            .map(|link| link.map_or_else(|| project.join(super::PROJECT_DIR), |l| l.folder))
        {
            Ok(folder) => Ok(Resolved {
                folder,
                recording: None,
            }),
            Err(Refusal::Records(link)) => Ok(Resolved {
                recording: Some((project.to_owned(), link.slug.clone())),
                folder: link.folder,
            }),
            Err(other) => Err(other),
        }
    }

    /// `flagged_slug`: the slug the registry records for `project`; `None` when it records none or cannot be read.
    #[must_use]
    pub fn flagged_slug(&self, project: &Path) -> Option<String> {
        let here = resolve(project).to_string_lossy().into_owned();
        let registry = self.registry().ok()?;
        registry
            .iter()
            .find(|e| e.raw_path == here)
            .and_then(Entry::slug)
            .map(str::to_owned)
    }

    /// `linked`: the link `project` resolves to, `None` for the local `.memory/`. A link found by remote is
    /// recorded in the registry on the way (`set_registry_link`).
    ///
    /// # Errors
    /// [`Refusal::Unreachable`] where Python raises, [`Refusal::Python`] for a path that cannot be resolved.
    pub fn linked(&self, project: &Path) -> Found {
        match self.unrecorded(project) {
            Err(Refusal::Records(link)) => {
                register::set_link(self.env, project, &self.today(), &link.slug);
                Ok(Some(link))
            }
            other => other,
        }
    }

    /// [`Locations::linked`] for a caller that records a link found by remote itself: that one is
    /// [`Refusal::Records`].
    ///
    /// # Errors
    /// As [`Locations::linked`], and [`Refusal::Records`].
    pub(crate) fn unrecorded(&self, project: &Path) -> Found {
        if let Some(known) = self.resolved.borrow().get(project) {
            return known.clone();
        }
        let answer = self.decide(project, &|| git_remotes(project, self.env));
        self.resolved
            .borrow_mut()
            .insert(project.to_owned(), answer.clone());
        answer
    }

    fn today(&self) -> String {
        self.capture
            .clone()
            .unwrap_or_else(|| config::today(self.env))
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
        // Python raises only when a live link needs the registry; else it goes on with none, and what it would
        // record in the registry fails as quietly (`set_registry_link` swallows the `ValueError`).
        let registry = match self.registry() {
            Ok(registry) => registry,
            Err(Invalid) if live => {
                let file = config::data_dir(self.env)
                    .map(|data| data.join("projects.json").display().to_string())
                    .unwrap_or_default();
                return Err(unreachable(format!(
                    "the registry of projects {file} cannot be read and the store holds linked projects; repair or delete the file."
                )));
            }
            Err(Invalid) => &[],
        };
        let registry_usable = self.registry().is_ok();
        let here = resolve(project).to_string_lossy().into_owned();
        // `_flagged` and `_write_flag` both take the first entry that holds the path
        let entry = registry.iter().find(|e| e.raw_path == here);
        let flagged = entry.and_then(Entry::slug);
        let wanted = self.env.get_exact("MEM_PROJECT_ID");
        let remotes = if wanted.is_some_and(|w| !w.is_empty()) || flagged.is_some() || live {
            remotes_of()?
        } else {
            Some(Vec::new())
        };
        if remotes.is_none() && (live || flagged.is_some()) {
            return Err(unreachable(
                "the store holds linked projects but could not read this repository's remotes"
                    .to_owned(),
            ));
        }
        if let (Some(wanted), Some(remotes)) = (wanted, &remotes) {
            let link = if remotes.is_empty() {
                Some(Self::named(wanted, found, "MEM_PROJECT_ID")?)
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
            let link = Self::named(slug, found, "the registry")?;
            if !shares_remote(link, remotes.as_deref().unwrap_or_default()) {
                // the path was reused by another repository: the flag goes and does not decide
                self.drop_flag(
                    project,
                    &format!(
                        "mem: the folder at this path is no longer the linked project {slug}; ignoring this \
                         machine's registry link. If this is the same project, run \"mem projects link\" here."
                    ),
                );
            } else if link.unlinked {
                self.drop_flag(
                    project,
                    &format!(
                        "mem: {slug} was unlinked on another machine; run \"mem projects unlink\" in this project \
                         to copy its memories back to .memory/."
                    ),
                );
                return Ok(None);
            } else {
                return Ok(Some(link.clone()));
            }
        }
        let (Some(links), Some(remotes)) = (found, remotes) else {
            return Ok(None);
        };
        self.by_remote(entry, links, &remotes, registry_usable)
    }

    /// A stale registry flag goes and says `line`.
    fn drop_flag(&self, project: &Path, line: &str) {
        register::clear_link(self.env, project);
        crate::platform::text_mode::write_stderr(&format!("{line}\n"));
    }

    /// `_by_remote`: the live link one of the remotes names, `origin` first. A match the registry does not hold is
    /// [`Refusal::Records`] unless there is no data folder to write to.
    fn by_remote(
        &self,
        entry: Option<&Entry>,
        links: &[Link],
        remotes: &[String],
        registry_usable: bool,
    ) -> Found {
        let writes = registry_usable && crate::config::data_dir(self.env).is_some();
        for remote in remotes {
            if let Some(link) = find_by_remote(links.iter().filter(|l| !l.unlinked), remote) {
                let recorded = entry.is_some_and(|e| e.slug() == Some(link.slug.as_str()));
                if writes && !recorded {
                    return Err(Refusal::Records(link.clone()));
                }
                return Ok(Some(link.clone()));
            }
        }
        let tombstoned = remotes.iter().any(|r| find_by_remote(links, r).is_some());
        if tombstoned
            && writes
            && let Some(entry) = entry.filter(|e| e.link.is_some())
        {
            register::clear_link(self.env, &entry.path);
        }
        Ok(None)
    }
}

impl Locations<'_> {
    /// `_named`: the link whose slug is `slug`; `why` says what named it. The refusal carries Python's text unless
    /// the store's links have a problem Python adds to it.
    fn named<'l>(slug: &str, found: Option<&'l [Link]>, why: &str) -> Result<&'l Link, Refusal> {
        let Some(links) = found else {
            return Err(unreachable(format!(
                "this project is linked to {slug} ({why}) but the store cannot be found"
            )));
        };
        links.iter().find(|l| l.slug == slug).ok_or_else(|| {
            unreachable(format!(
                "this project is linked to {slug} ({why}) but the store holds no folder for it"
            ))
        })
    }
}

/// A project's memory folder and the registry write Python makes while it resolves it (`_by_remote`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub folder: PathBuf,
    /// The project and the slug Python records in the registry when it finds the link by remote.
    recording: Option<(PathBuf, String)>,
}

impl Resolved {
    /// Whether Python writes the registry while it resolves this folder.
    #[must_use]
    pub fn records(&self) -> bool {
        self.recording.is_some()
    }

    /// `set_registry_link`: the registry write of the resolution, as Python's two writes (the project, then its
    /// link). Best effort, as Python. Nothing for a folder that needs none.
    pub fn record(&self, env: &Env, today: &str) {
        if let Some((project, slug)) = &self.recording {
            register::set_link(env, project, today, slug);
        }
    }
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
