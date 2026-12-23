//! `mem curate` without options or with `--project` or `--global`: the read-only curation queue
//! (`commands/curate.py`: `cmd_curate`, `_curate_report`, `_curate_project_syntheses`).
//!
//! Read, decide, print: the memories of the asked scopes, their decision items and the lines of the queue (`queue`).
//! A memory file or project synthesis that cannot be read is left out with a warning on stderr; folders that cannot
//! be resolved are a refusal. A lesson whose balance got worse is printed with its tallies, after the rules block's cap
//! has been counted over both scopes. Nothing is written.
//!
//! `--done` (`curate_done`) records the pass over the same folders: the decision keys and the day, in the two state
//! files of the data folder, one after the other as Python writes them. A store that is a git repository is then
//! committed and synced, and its curation logs trimmed (`_curate_commit_pass`): the caller passes the validator
//! (`mem check` sits above this module). What the commit point or the trim cannot do (`point::decide`,
//! `sync::start`, `trim::unread`) is a refusal settled before the first write.

mod apply;
mod done;
mod new_since;
mod queue;

use super::command::{read_only_refusal, refuse_unreachable};
use super::curation::{Marks, Options, Passes, decisions, project_key};
use super::locations::Resolved;
use super::search::{Folders, forget_after_of, marks_at_start, unresolved};
use super::{
    Attempts, Fill, Memory, Outcome, PROJECT_DIR, Scope, done, in_read_only_store, load_memories,
};
use crate::config::{Env, data_dir};
use crate::files::{self, is_dir, resolve};
use crate::platform::safe_io::replace_file;
use crate::store_history::auto_state::run_lock_held;
use crate::store_history::git_run::Process;
use crate::store_history::point::{self, Commit};
use crate::store_history::sync::Sync;
use crate::store_history::trim;
pub use apply::{Action, Attach, apply_safe, parse_actions};
pub use new_since::{MemoryFiles, memory_files};
use queue::{Scoped, Settings, lines};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Which scopes `mem curate` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Only {
    Project,
    Global,
    Both,
}

/// What a call needs: the environment, the working folder, the store named or configured when it is a folder, and
/// the day.
pub struct Call<'a> {
    pub env: &'a Env,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
    pub only: Only,
    pub today: &'a str,
    /// `MEM_SANDBOX=1` (`platform::sandbox::active`): the project scope is its own `.memory/` only.
    pub sandboxed: bool,
}

/// The folders of the scopes asked for, and what the project block needs.
struct Places {
    /// The project root and its memory folder, when the working folder is in a project.
    project: Option<(PathBuf, PathBuf)>,
    global: Option<PathBuf>,
    /// The registry write Python makes while it finds a linked folder by remote, made once the call goes on.
    resolved: Option<Resolved>,
}

impl Places {
    fn record(&self, call: &Call<'_>) {
        if let Some(resolved) = &self.resolved {
            resolved.record(call.env, call.today);
        }
    }
}

fn places(call: &Call<'_>) -> Result<Places, Outcome> {
    let folders = Folders::new(call.env, call.sandboxed).map_err(|why| unresolved(&why))?;
    let root = folders
        .project_root(call.cwd, None)
        .map_err(|why| unresolved(&why))?;
    let (project, resolved) = match root {
        Some(root) => match folders.resolved_or_stop(&root) {
            Ok(Ok(resolved)) => (Some((root, resolved.folder.clone())), Some(resolved)),
            Ok(Err(message)) => return Err(refuse_unreachable(&message)),
            Err(why) => return Err(unresolved(&why)),
        },
        None => (None, None),
    };
    let global = folders
        .memories_root(call.store)
        .map_err(|why| unresolved(&why))?;
    Ok(Places {
        project,
        global,
        resolved,
    })
}

/// The project synthesis blocks of the queue: the lines printed after the others, and whether the project holds no
/// synthesis at all (the "none yet" block may then print).
pub struct SynthesisBlock {
    pub lines: Vec<String>,
    pub none: bool,
}

/// Reads the project syntheses of (project root, memory folder), as `_curate_project_syntheses` does; the reason
/// Python must answer for what it cannot read exactly. Passed in by the caller: the syntheses sit above this module.
pub type SynthesisReader<'a> = &'a dyn Fn(&Path, &Path) -> Result<SynthesisBlock, &'static str>;

/// The synthesis block of the project when the scopes asked include it, and the warning for one that cannot be read.
fn synthesis_block(
    places: &Places,
    only: Only,
    read: SynthesisReader<'_>,
) -> (SynthesisBlock, String) {
    let empty = SynthesisBlock {
        lines: Vec::new(),
        none: false,
    };
    let (Some((root, folder)), Only::Project | Only::Both) = (&places.project, only) else {
        return (empty, String::new());
    };
    match read(root, folder) {
        Ok(block) => (block, String::new()),
        Err(why) => (
            empty,
            format!(
                "mem: the project syntheses of {} are not listed: {why}\n",
                folder.display()
            ),
        ),
    }
}

/// A scope as loaded: its memories, the memory folder and the project root (for a project scope).
struct Loaded {
    scope: Scope,
    memories: Vec<Memory>,
    /// The project root and the folder its memories were read from.
    root: Option<PathBuf>,
    folder: Option<PathBuf>,
}

fn load(call: &Call<'_>, places: &Places) -> Result<Vec<Loaded>, Outcome> {
    let mut loaded = Vec::new();
    if call.only != Only::Global {
        let (root, folder, memories) = match &places.project {
            Some((root, folder)) => (
                Some(root.clone()),
                Some(folder.clone()),
                load_memories(folder, Scope::Project),
            ),
            None => (None, None, Vec::new()),
        };
        loaded.push(Loaded {
            scope: Scope::Project,
            memories,
            root,
            folder,
        });
    }
    if call.only != Only::Project {
        let memories = places
            .global
            .as_deref()
            .map_or_else(Vec::new, |folder| load_memories(folder, Scope::Global));
        loaded.push(Loaded {
            scope: Scope::Global,
            memories,
            root: None,
            folder: None,
        });
    }
    Ok(loaded)
}

fn scope_words(only: Only) -> &'static str {
    match only {
        Only::Global => " --global",
        Only::Project => "",
        Only::Both => " --all",
    }
}

/// One line on stderr per memory file that cannot be read: it is left out of the queue.
fn skipped(loaded: &[Loaded]) -> String {
    let mut out = String::new();
    for memory in loaded.iter().flat_map(|l| &l.memories) {
        if let (Some(error), Some(path)) = (&memory.error, &memory.path) {
            let _ = writeln!(out, "mem: skipped {}: {error}", path.display());
        }
    }
    out
}

/// The memories of the scope not asked for, loaded quietly: they still count toward the cap of the rules block
/// (`_curate_worse_lines`).
fn unasked_memories(call: &Call<'_>, places: &Places) -> Vec<Memory> {
    match call.only {
        Only::Both => Vec::new(),
        Only::Global => places
            .project
            .as_ref()
            .map_or_else(Vec::new, |(_, folder)| {
                load_memories(folder, Scope::Project)
            }),
        Only::Project => places
            .global
            .as_deref()
            .map_or_else(Vec::new, |folder| load_memories(folder, Scope::Global)),
    }
}

/// The decision items of every loaded scope (`_curate_decisions`).
fn found<'a>(
    loaded: &'a [Loaded],
    attempts: &Attempts,
    today: &str,
) -> Result<Vec<Scoped<'a>>, Outcome> {
    let mut scopes = Vec::new();
    for each in loaded {
        let key = match &each.root {
            Some(root) => Some(project_key(&resolve(root)).ok_or_else(|| {
                refuse_unreachable(&format!(
                    "the project path {} is not UTF-8: rename it",
                    root.display()
                ))
            })?),
            None => None,
        };
        // a linked project marks nothing (`tracked_memories`: its memories are not in the repository)
        let marks = each.root.as_deref().map(|root| {
            let own = each.folder.as_deref() == Some(root.join(PROJECT_DIR).as_path());
            marks_at_start(root, own)
        });
        let items = decisions(
            &each.memories,
            today,
            Options {
                fill: Some(Fill {
                    attempts,
                    project_key: key.as_deref(),
                    tracked: marks.as_ref(),
                }),
                ..Options::default()
            },
        );
        let items = items.map_err(|why| refuse_unreachable(&why.0))?;
        scopes.push(Scoped {
            scope: each.scope,
            memories: each
                .memories
                .iter()
                .filter(|m| m.superseded_by.is_none())
                .collect(),
            found: items,
        });
    }
    Ok(scopes)
}

/// Runs `mem curate` for the scopes asked and answers with the queue; nothing is written.
#[must_use]
pub fn curate(call: &Call<'_>, synthesis: SynthesisReader<'_>) -> Outcome {
    match report(call, synthesis) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn report(call: &Call<'_>, synthesis: SynthesisReader<'_>) -> Result<Outcome, Outcome> {
    let places = places(call)?;
    let loaded = load(call, &places)?;
    let attempts = Attempts::read(data_dir(call.env).as_deref()).unwrap_or_default();
    // every refusal is settled before the synthesis reader runs git (`git status` may refresh `.git/index`)
    let scopes = found(&loaded, &attempts, call.today)?;
    let (block, unlisted) = synthesis_block(&places, call.only, synthesis);
    let unasked = unasked_memories(call, &places);
    let raw_of = |scope: Scope| -> &[Memory] {
        loaded
            .iter()
            .find(|l| l.scope == scope)
            .map_or(unasked.as_slice(), |l| l.memories.as_slice())
    };
    let forget_after = |memory: &Memory| forget_after_of(call.env, call.store, memory);
    let settings = Settings {
        today: call.today,
        scope_words: scope_words(call.only),
        forget_after: &forget_after,
        no_project_synthesis: block.none,
        synthesis_lines: &block.lines,
        raw_project: raw_of(Scope::Project),
        raw_global: raw_of(Scope::Global),
        rules_off: call.env.get_exact("MEM_LOADED_RULES") == Some("off"),
    };
    let out = lines(&scopes, &settings).map_err(|why| refuse_unreachable(&why.0))?;
    let stdout = if out.is_empty() {
        String::new()
    } else {
        format!("{}\n", out.join("\n"))
    };
    places.record(call);
    Ok(done(stdout, skipped(&loaded) + &unlisted, 0))
}

/// A folder a pass covers: its scope, its resolved path and the decision keys of its queue.
struct Covered {
    scope: Scope,
    path: String,
    keys: Vec<String>,
}

fn covered(
    places: &Places,
    loaded: &[Loaded],
    scopes: &[Scoped<'_>],
) -> Result<Vec<Covered>, Outcome> {
    let mut out: Vec<Covered> = Vec::new();
    for (each, scoped) in loaded.iter().zip(scopes) {
        let folder = match each.scope {
            Scope::Project => places.project.as_ref().map(|(_, folder)| folder.as_path()),
            Scope::Global => places.global.as_deref(),
        };
        let Some(folder) = folder.filter(|f| is_dir(f)) else {
            continue;
        };
        let Some(path) = resolve(folder).to_str().map(str::to_owned) else {
            return Err(refuse_unreachable(&format!(
                "the memory folder {} is not UTF-8: rename it",
                folder.display()
            )));
        };
        // two scopes in one folder: recorded once, as the later scope
        out.retain(|c| c.path != path);
        let keys = scoped.found.keys().into_keys().collect();
        out.push(Covered {
            scope: each.scope,
            path,
            keys,
        });
    }
    Ok(out)
}

/// The state file `name` of the data folder; refused when it exists and cannot be read, so no record is dropped.
fn state_file(dir: &Path, name: &str) -> Result<PathBuf, Outcome> {
    let path = dir.join(name);
    match std::fs::read(&path) {
        Ok(_) => Ok(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path),
        Err(error) => Err(done(
            String::new(),
            format!("mem: {}\n", files::io_error(&path, &error).message),
            2,
        )),
    }
}

fn write_state(path: &Path, text: &str) -> Result<(), Outcome> {
    let result = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| replace_file(path, text.as_bytes(), None));
    result.map_err(|error| {
        done(
            String::new(),
            format!("mem: {}\n", files::io_error(path, &error).message),
            2,
        )
    })
}

/// Runs `mem curate --done` for the scopes asked: records the keys and the day of the folders covered and says how
/// many items each held.
#[must_use]
pub fn curate_done(call: &Call<'_>, commit: &Commit<'_>) -> Outcome {
    match record(call, commit) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn record(call: &Call<'_>, commit: &Commit<'_>) -> Result<Outcome, Outcome> {
    let places = places(call)?;
    let loaded = load(call, &places)?;
    let attempts = Attempts::read(data_dir(call.env).as_deref()).unwrap_or_default();
    let scopes = found(&loaded, &attempts, call.today)?;
    let covered = covered(&places, &loaded, &scopes)?;
    // `_curate_pass_of`: the first covered folder inside a read-only store is refused, before anything is recorded
    if let Some(folder) = covered
        .iter()
        .find(|c| in_read_only_store(call.store, &[Path::new(&c.path)]))
    {
        return Err(read_only_refusal(folder.scope));
    }
    let git = Repository::of(call, commit)?;
    if covered.is_empty() {
        let sync = start_sync(git.as_ref(), call, commit)?;
        places.record(call);
        return Ok(done(
            String::new(),
            commit_pass(git.as_ref(), call, commit, sync),
            0,
        ));
    }
    let Some(dir) = data_dir(call.env) else {
        return Err(done(
            String::new(),
            "mem: no data folder: set MEM_DATA or HOME\n".to_owned(),
            2,
        ));
    };
    let marks_path = state_file(&dir, "curated-items.json")?;
    let passes_path = state_file(&dir, "curated.json")?;
    let marks = Marks::read(call.env).unwrap_or_default();
    let passes = Passes::read(call.env).unwrap_or_default();
    let keys: Vec<(&str, Vec<String>)> = covered
        .iter()
        .map(|c| (c.path.as_str(), c.keys.clone()))
        .collect();
    let paths: Vec<&str> = covered.iter().map(|c| c.path.as_str()).collect();
    let sync = start_sync(git.as_ref(), call, commit)?;
    places.record(call);
    let marks_text = done::marks_text(&marks.after_pass(&keys));
    let passes_text = done::passes_text(&passes.after_pass(&paths, call.today));
    write_state(&marks_path, &marks_text)?; // first: a failed write leaves the pass date where it was
    write_state(&passes_path, &passes_text)?;
    let mut ordered: Vec<&Covered> = covered.iter().collect();
    ordered.sort_by_key(|c| c.scope != Scope::Global);
    let mut stdout = String::new();
    for c in ordered {
        let label = if c.scope == Scope::Global {
            "global"
        } else {
            "project"
        };
        let _ = writeln!(
            stdout,
            "recorded {} ({label})",
            counted(c.keys.len(), "item")
        );
    }
    let stderr = skipped(&loaded) + &commit_pass(git.as_ref(), call, commit, sync);
    Ok(done(stdout, stderr, 0))
}

/// The store when it is a git repository (`is_repo`), with what the commit after the pass needs.
struct Repository<'a> {
    store: &'a Path,
    runner: Process,
}

impl<'a> Repository<'a> {
    /// `None` for a store that is no repository; the hand-over when Python must commit or trim. Reads only.
    fn of(call: &Call<'a>, commit: &Commit<'_>) -> Result<Option<Self>, Outcome> {
        let Some(store) = call.store else {
            return Ok(None);
        };
        let git = store.join(".git");
        if files::stat_raises(&git) {
            return Err(refuse_unreachable(&format!(
                "cannot look at {}: check the store path",
                git.display()
            )));
        }
        if !git.exists() {
            return Ok(None);
        }
        let uncommittable = |why: &str| {
            refuse_unreachable(&format!(
                "the store {} cannot be committed: {why}",
                store.display()
            ))
        };
        let runner = point::decide(store, call.env, commit.judge).map_err(uncommittable)?;
        if let Some(why) = trim::unread(store, commit.now) {
            return Err(uncommittable(why));
        }
        Ok(Some(Self { store, runner }))
    }
}

/// The sync's read side, before the first write: `None` for a store that syncs nothing.
fn start_sync<'a>(
    git: Option<&'a Repository<'_>>,
    call: &Call<'_>,
    commit: &Commit<'_>,
) -> Result<Option<Sync<'a>>, Outcome> {
    let Some(git) = git else {
        return Ok(None);
    };
    point::start_sync(git.store, call.env, &git.runner, commit.started).map_err(|why| {
        refuse_unreachable(&format!(
            "the store {} cannot be synced: {why}",
            git.store.display()
        ))
    })
}

/// `_curate_commit_pass`: commit the store (and sync it), then trim its logs unless a run holds the store; what it
/// prints on stderr. Nothing for a store that is no repository.
fn commit_pass(
    git: Option<&Repository<'_>>,
    call: &Call<'_>,
    commit: &Commit<'_>,
    sync: Option<Sync<'_>>,
) -> String {
    let Some(git) = git else {
        return String::new();
    };
    let message =
        |files: usize| format!("curation pass {}: {}", call.today, counted(files, "file"));
    let report = point::commit_with(
        git.store,
        call.env,
        &git.runner,
        commit.judge,
        commit.now.as_secs_f64(),
        &message,
    );
    let push = point::sync_after(sync, &report);
    let stderr = point::settle(git.store, call.env, &report, push);
    // git holds the older states now: the logs keep 30 days. Not while an automatic run may be appending to them
    if report.error.is_none() && !run_lock_held(data_dir(call.env).as_deref(), git.store) {
        trim::trim_logs_locked(git.store, commit.now);
    }
    stderr
}

/// `counted`: `1 item`, `2 items`.
fn counted(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}
