//! The memory side of `mem search`: which memory lists a search sees from a working folder, and the hits of each for
//! a query (`memories/visible.py::search_lists`, `memories/matching.py::match_memories`, `commands/read.py`).
//!
//! [`load`] reads the lists once per command: this project, its parents nearest first, its children when asked, and
//! global, without the global memories still unconfirmed (`sightings.quarantined`). [`Loaded::hits`] answers one
//! query. Other projects by name and every printing concern stay with the command.
//!
//! Not ported, so [`load`] returns [`Unsupported`] and the caller hands the command to Python: where resolving a
//! linked project would make Python write the registry or print a line (`memories::locations::Refusal`), a broken
//! `workspace.toml`, a `~user` path. The repository mark of a tracked parent record
//! (`marked_tracked`) only changes how a hit prints, so it is not read here.

pub(in crate::memories) use super::folders::unresolved;
mod hits;
mod lifetimes;
mod line;
mod shown;
mod tracked;

pub(crate) use super::folders::{Folders, parent_labels};
use crate::config::Env;
use crate::files::resolve;
use crate::memories::sightings::quarantined;
use crate::memories::{Memory, Scope, Unsupported, load_memories, load_memories_within};
pub(crate) use hits::{Stage, stage};
pub(crate) use lifetimes::forget_after_of;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use hits::ScopeHits;
pub use line::{handle_line, memory_line};
pub(crate) use line::{status_label, unconfirmed};
pub(in crate::memories) use shown::shown_from;
pub use shown::{Bases, shown_error, shown_path};
pub use tracked::{Marks, marks_at_start, marks_of};

/// `parents.MAX_PARENT_FILES`: a parent or child with more `*.md` files is dropped whole.
pub(in crate::memories) const MAX_PARENT_FILES: usize = 2000;
/// `parents.PARENT_BUDGET_SECONDS`: shared by all parents.
const PARENT_BUDGET: Duration = Duration::from_millis(250);

/// `parents.parent_budget`: [`PARENT_BUDGET`], or the milliseconds of `MEM_TEST_PARENT_BUDGET_MS` when
/// `MEM_TEST_CLOCK=1` (a test-only override, like `MEM_TODAY`).
fn parent_budget(env: &Env) -> Duration {
    env.get("MEM_TEST_PARENT_BUDGET_MS")
        .filter(|v| env.get("MEM_TEST_CLOCK") == Some("1") && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse().ok())
        .map_or(PARENT_BUDGET, Duration::from_millis)
}

/// What a search is asked from.
pub struct Request<'a> {
    /// The working folder; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    pub env: &'a Env,
    /// `MEM_SANDBOX=1`: no links, parents or children.
    pub sandboxed: bool,
    /// The store named by `--root` when it is a folder.
    pub store: Option<&'a Path>,
    /// Also search the projects inside this one.
    pub children: bool,
    /// Resolved paths whose records parents and children leave out (a project asked for by name prints once).
    pub exclude: &'a HashSet<PathBuf>,
    /// The other projects asked for with `--project` and `--all-projects`, from [`other_projects`].
    pub others: &'a [Other],
    /// The clock of the parents' time budget, read once the project and global memories are loaded and the
    /// parents found, where Python's `parents.py` starts it.
    pub clock: fn() -> Instant,
}

/// A registered project a search was asked to read besides this one.
#[derive(Debug, Clone)]
pub struct Other {
    pub name: String,
    pub folder: PathBuf,
}

/// `common._other_projects` for registered projects: the folders of `names` (and of every registered project when
/// `every`) without the current one, registry order first, each once.
///
/// # Errors
/// [`Unsupported`] for a name the registry does not hold (Python looks for a store link or words a refusal), an
/// unreadable registry, a registry naming a project twice, or a project Python resolves with side effects.
pub fn other_projects(
    (env, sandboxed): (&Env, bool),
    cwd: Option<&Path>,
    (names, every): (&[String], bool),
) -> Result<Vec<Other>, Unsupported> {
    let folders = Folders::new(env, sandboxed)?;
    let registry = folders.registry()?;
    let registered = |name: &str| registry.iter().find(|entry| entry.name == name);
    if registry
        .iter()
        .enumerate()
        .any(|(i, a)| registry[..i].iter().any(|b| b.name == a.name))
    {
        return Err(Unsupported::new("a registry that names a project twice"));
    }
    if names.iter().any(|name| registered(name).is_none()) {
        return Err(Unsupported::new(
            "a project name the registry does not hold",
        ));
    }
    let current = match cwd {
        Some(cwd) => folders.project_root(cwd, None)?.map(|root| resolve(&root)),
        None => None,
    };
    let mut chosen: Vec<&str> = Vec::new();
    let all = registry.iter().map(|entry| entry.name.as_str());
    for name in all
        .filter(|_| every)
        .chain(names.iter().map(String::as_str))
    {
        if !chosen.contains(&name) {
            chosen.push(name);
        }
    }
    let mut others = Vec::new();
    for name in chosen {
        let Some(entry) = registered(name) else {
            continue;
        };
        if current
            .as_deref()
            .is_some_and(|here| same_path(here, &entry.path))
        {
            continue;
        }
        others.push(Other {
            name: name.to_owned(),
            folder: folders.memory_folder(&entry.path)?,
        });
    }
    Ok(others)
}

/// The memories of one scope, under the label that names it in output.
#[derive(Debug)]
pub struct Held {
    pub label: String,
    pub memories: Vec<Memory>,
}

/// What a query is shown: the cap per scope and whether every status counts.
#[derive(Debug, Clone, Copy)]
pub struct Shown {
    pub cap: usize,
    pub all_memories: bool,
}

/// The lists a search reads, in the order it prints them.
#[derive(Debug)]
pub struct Loaded {
    pub scopes: Vec<Held>,
    /// The files that could not be read as memories, with their `Memory.error` (the command says `skipped <path>` for each).
    pub skipped: Vec<(PathBuf, String)>,
    /// The parents and children left out for size or time (one stderr line each).
    pub dropped: Vec<String>,
    /// The line for each linked child left out because its folder cannot be reached: the command prints them on
    /// standard error.
    pub unreachable: Vec<String>,
    /// The project root the lists were read from (`shown_path` names files relative to it).
    pub project: Option<PathBuf>,
    /// The labels of the projects asked for by name that are parents of this one: they keep a parent's marks.
    pub parents_asked: Vec<String>,
}

/// The lists as `search_lists` returns them, before any filter.
#[derive(Debug)]
pub struct Lists {
    /// Label and records of each list, in the order a search prints them.
    pub lists: Vec<(String, Vec<Memory>)>,
    /// The parents and children left out for size or time (one stderr line each).
    pub dropped: Vec<String>,
    /// The line for each linked child left out because its folder cannot be reached: the command prints them on
    /// standard error.
    pub unreachable: Vec<String>,
    /// The project root the lists were read from.
    pub project: Option<PathBuf>,
    /// The labels of the projects asked for by name that are parents of this one (`mark_if_parent`).
    pub parents_asked: Vec<String>,
}

/// `search_lists`: the project, its parents nearest first, its children when asked, then global.
///
/// # Errors
/// [`Unsupported`] for a case Python must answer.
pub fn load_lists(request: &Request) -> Result<Lists, Unsupported> {
    let folders = Folders::new(request.env, request.sandboxed)?;
    let root = match request.cwd {
        Some(cwd) => folders.project_root(cwd, None)?,
        None => None,
    };
    // a project asked for by name is read first, and prints once, as that project
    let (asked, parents_asked) = load_asked(&folders, request)?;
    let asked_paths: HashSet<PathBuf> = asked
        .iter()
        .flat_map(|(_, found)| found.iter())
        .filter_map(|m| m.path.as_deref().map(resolve))
        .collect();
    let project = match &root {
        Some(root) => load_memories(&folders.memory_folder(root)?, Scope::Project),
        None => Vec::new(),
    };
    let global = match folders.memories_root(request.store)? {
        Some(folder) => load_memories(&folder, Scope::Global),
        None => Vec::new(),
    };
    let kept = |found: Vec<Memory>| -> Vec<Memory> {
        found
            .into_iter()
            .filter(|m| {
                !m.path.as_deref().is_some_and(|p| {
                    let p = resolve(p);
                    request.exclude.contains(&p) || asked_paths.contains(&p)
                })
            })
            .collect()
    };
    let (mut dropped, mut unreachable_lines) = (Vec::new(), Vec::new());
    let mut lists = vec![("project".to_owned(), project)];
    let parents = match request.cwd {
        Some(cwd) => folders.parents(cwd)?,
        None => Vec::new(),
    };
    let started = (request.clock)();
    let budget = parent_budget(request.env);
    for (folder, label) in parents.iter().zip(parent_labels(&parents)) {
        let loaded = load_memories_within(
            &folders.memory_folder(folder)?,
            Scope::Project,
            MAX_PARENT_FILES,
            || started.elapsed() > budget,
        );
        match loaded {
            Some(found) => lists.push((label, kept(found))),
            None => dropped.push(folder.display().to_string()),
        }
    }
    if let (true, Some(root)) = (request.children, &root) {
        let (children, unreachable) = folders.children_and_unreachable(root)?;
        // the reader of these lines ends each one itself
        unreachable_lines.extend(
            unreachable
                .iter()
                .map(|child| child.skipped_line().trim_end().to_owned()),
        );
        for child in children {
            match load_memories_within(&child.folder, Scope::Project, MAX_PARENT_FILES, || false) {
                Some(found) => lists.push((format!("child: {}", child.name), kept(found))),
                None => dropped.push(child.name),
            }
        }
    }
    lists.push(("global".to_owned(), global));
    lists.extend(asked);
    Ok(Lists {
        lists,
        dropped,
        unreachable: unreachable_lines,
        project: root,
        parents_asked,
    })
}

/// The one list `show` looks a handle up in under `--project NAME` (`common._memory_pools`): that registered
/// project alone, labelled `project`; `parents_asked` is not empty when it is a parent of this one (its records keep
/// the parent's marks).
///
/// # Errors
/// [`Unsupported`] for a name the registry does not hold (Python looks for a store link), a registry Python
/// words an error for, or a case the lists cannot read.
pub fn load_named_list(request: &Request, name: &str) -> Result<Lists, Unsupported> {
    let folders = Folders::new(request.env, request.sandboxed)?;
    let registry = folders.registry()?;
    let entry = registry
        .iter()
        .find(|entry| entry.name == name)
        .ok_or_else(|| Unsupported::new("a project name the registry does not hold"))?;
    let named = [Other {
        name: name.to_owned(),
        folder: folders.memory_folder(&entry.path)?,
    }];
    let asked = Request {
        others: &named,
        ..*request
    };
    let (mut lists, parents_asked) = load_asked(&folders, &asked)?;
    for (label, _) in &mut lists {
        "project".clone_into(label);
    }
    let project = match request.cwd {
        Some(cwd) => folders.project_root(cwd, None)?,
        None => None,
    };
    Ok(Lists {
        lists,
        dropped: Vec::new(),
        unreachable: Vec::new(),
        project,
        parents_asked,
    })
}

/// The lists of the projects asked for and the labels of those that keep a parent's marks.
type Asked = (Vec<(String, Vec<Memory>)>, Vec<String>);

/// The records of the projects asked for, labelled `project: NAME`, and the labels of those that are a parent of
/// this project: their records keep the parent's marks in Python (`mark_if_parent`).
fn load_asked(folders: &Folders, request: &Request) -> Result<Asked, Unsupported> {
    let mut asked = Vec::new();
    let mut marked = Vec::new();
    let mut parents = None;
    for other in request.others {
        let found = load_memories(&other.folder, Scope::Project);
        let label = format!("project: {}", other.name);
        if !found.is_empty() {
            let cwd = request
                .cwd
                .ok_or_else(|| Unsupported::new("a working folder that cannot be read"))?;
            let parent = other.folder.parent().map(resolve);
            let parents = parents.get_or_insert_with(|| folders.parents(cwd));
            let all = parents.as_ref().map_err(Clone::clone)?;
            if parent.is_some_and(|p| all.contains(&p)) {
                marked.push(label.clone());
            }
        }
        asked.push((label, found));
    }
    Ok((asked, marked))
}

/// `search_lists` followed by the skip and quarantine filters of `_search_load_memories`.
///
/// # Errors
/// [`Unsupported`] for a case Python must answer.
pub fn load(request: &Request) -> Result<Loaded, Unsupported> {
    let Lists {
        lists,
        dropped,
        unreachable,
        project,
        parents_asked,
    } = load_lists(request)?;
    let skipped = lists
        .iter()
        .flat_map(|(_, found)| found.iter())
        .filter_map(|m| Some((m.path.clone()?, m.error.clone()?)))
        .collect();
    let scopes = lists
        .into_iter()
        .map(|(label, found)| Held {
            label,
            memories: found.into_iter().filter(|m| !quarantined(m)).collect(),
        })
        .collect();
    Ok(Loaded {
        scopes,
        skipped,
        dropped,
        unreachable,
        project,
        parents_asked,
    })
}

impl Loaded {
    /// The hits of each non-empty scope for `query_tokens` on `today` (an ISO date), in scope order.
    /// `store` is the folder `--root` names, which holds the store's settings.
    #[must_use]
    pub fn hits(
        &self,
        query_tokens: &[String],
        today: &str,
        shown: Shown,
        (env, store): (&Env, Option<&Path>),
    ) -> Vec<ScopeHits<'_>> {
        self.scopes
            .iter()
            .filter(|held| !held.memories.is_empty())
            .map(|held| {
                let forget_after = lifetimes::forget_after_of(env, store, &held.memories[0]);
                hits::scope_hits(
                    &held.label,
                    &held.memories,
                    query_tokens,
                    today,
                    (shown.cap, shown.all_memories, forget_after),
                )
            })
            .collect()
    }
}

/// `Path ==` as `pathlib` compares on the platform: on Windows `os.path.normcase` lowercases and turns `/` into `\`.
fn same_path(left: &Path, right: &Path) -> bool {
    if cfg!(windows) {
        let fold = |path: &Path| path.to_string_lossy().to_lowercase().replace('/', "\\");
        fold(left) == fold(right)
    } else {
        left == right
    }
}
