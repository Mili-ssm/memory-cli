//! `mem curate` without options or with `--project` or `--global`: the read-only curation queue
//! (`commands/curate.py`: `cmd_curate`, `_curate_report`, `_curate_project_syntheses`).
//!
//! Read, decide, print: the memories of the asked scopes, their decision items and the lines of the queue (`queue`).
//! Everything Python words in another way, or reads further than this port does, is the [`Outcome::Defer`] of the call,
//! settled before anything is printed: a memory file that cannot be read (Python names it on stderr), a location Python
//! resolves with side effects, a project synthesis this port does not read. A lesson whose balance got worse is printed
//! with its tallies, after the rules block's cap has been counted over both scopes. Nothing is written.
//!
//! `--done` (`curate_done`) records the pass over the same folders: the decision keys and the day, in the two state
//! files of the data folder, one after the other as Python writes them. A store that is a git repository is then
//! committed and synced, and its curation logs trimmed (`_curate_commit_pass`): the caller passes the validator
//! (`mem check` sits above this module). What the commit point or the trim leave to Python (`point::decide`,
//! `sync::start`, `trim::unread`) is a deferral settled before the first write.

mod apply;
mod done;
mod new_since;
mod queue;

use super::command::{defer_shape, read_only_refusal, refuse_unreachable};
use super::curation::{Marks, Options, Passes, decisions, project_key};
use super::locations::Resolved;
use super::search::{Folders, forget_after_of, marks_at_start};
use super::{
    Attempts, Fill, Memory, Outcome, PROJECT_DIR, Scope, defer_byte_exact, defer_unported, done,
    in_read_only_store, load_memories,
};
use crate::config::{Env, data_dir};
use crate::files::{self, is_dir, is_link, resolve};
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

const SYNTHESES_DIR: &str = "syntheses";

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
    let Ok(folders) = Folders::new(call.env, call.sandboxed) else {
        return defer_unported("a location Python resolves with side effects");
    };
    let Ok(root) = folders.project_root(call.cwd, None) else {
        return defer_unported("a project root Python resolves with side effects");
    };
    let (project, resolved) = match root {
        Some(root) => match folders.resolved_or_stop(&root) {
            Ok(Ok(resolved)) => (Some((root, resolved.folder.clone())), Some(resolved)),
            Ok(Err(message)) => return Err(refuse_unreachable(&message)),
            Err(shape) => return defer_shape(shape),
        },
        None => (None, None),
    };
    let Ok(global) = folders.memories_root(call.store) else {
        return defer_unported("a global folder Python resolves differently");
    };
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

/// The synthesis block of the project when the scopes asked include it; a linked folder of syntheses is Python's.
fn synthesis_block(
    places: &Places,
    only: Only,
    read: SynthesisReader<'_>,
) -> Result<SynthesisBlock, Outcome> {
    let empty = SynthesisBlock {
        lines: Vec::new(),
        none: false,
    };
    let (Some((root, folder)), Only::Project | Only::Both) = (&places.project, only) else {
        return Ok(empty);
    };
    if is_link(&folder.join(SYNTHESES_DIR)) {
        return defer_unported("a linked folder of project syntheses");
    }
    match read(root, folder) {
        Ok(block) => Ok(block),
        Err(why) => defer_unported(why),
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
    if loaded
        .iter()
        .flat_map(|l| &l.memories)
        .any(|m| m.error.is_some())
    {
        return defer_byte_exact("a memory file Python names on stderr");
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
            Some(root) => match project_key(&resolve(root)) {
                Some(key) => Some(key),
                None => return defer_unported("a project path that is not UTF-8"),
            },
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
        let Ok(items) = items else {
            return defer_unported("a day Python's date arithmetic overflows on");
        };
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
    let Ok(attempts) = Attempts::read(data_dir(call.env).as_deref()) else {
        return defer_unported("a fill attempts file only Python's json reads");
    };
    // every hand-over is settled before the synthesis reader runs git (`git status` may refresh `.git/index`)
    let scopes = found(&loaded, &attempts, call.today)?;
    let block = synthesis_block(&places, call.only, synthesis)?;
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
    let Ok(out) = lines(&scopes, &settings) else {
        return defer_unported("a day Python's date arithmetic overflows on");
    };
    let stdout = if out.is_empty() {
        String::new()
    } else {
        format!("{}\n", out.join("\n"))
    };
    places.record(call);
    Ok(done(stdout, String::new(), 0))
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
            return defer_unported("a folder path that is not UTF-8");
        };
        if out.iter().any(|c| c.path == path) {
            return defer_unported("two scopes in one folder");
        }
        let keys = scoped.found.keys().into_keys().collect();
        out.push(Covered {
            scope: each.scope,
            path,
            keys,
        });
    }
    Ok(out)
}

/// The state file `name` of the data folder as Python's `_write_*` finds it: its path, and an `Err` for what only
/// Python words (it exists and cannot be read, or the file or its folder is a link).
fn state_file(dir: &Path, name: &str) -> Result<PathBuf, Outcome> {
    let path = dir.join(name);
    if is_link(&path) || is_link(dir) {
        return defer_unported("a linked state file");
    }
    match std::fs::read(&path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return defer_unported("a state file that cannot be read"),
    }
    Ok(path)
}

/// Python words a failed write with the random name of its temporary file (`[Errno 13] ...: '.x.json.k3j.tmp'`), which
/// no port can repeat: a data folder (or the nearest one that exists) that takes no file is Python's, decided before
/// the first write.
fn takes_files(dir: &Path) -> Result<(), Outcome> {
    let nearest = dir
        .ancestors()
        .find(|p| std::fs::symlink_metadata(p).is_ok());
    match nearest {
        Some(folder) if folder.is_dir() && tempfile::tempfile_in(folder).is_ok() => Ok(()),
        _ => defer_unported("a data folder that takes no new file"),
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
    let Ok(attempts) = Attempts::read(data_dir(call.env).as_deref()) else {
        return defer_unported("a fill attempts file only Python's json reads");
    };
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
        return defer_unported("no data folder");
    };
    takes_files(&dir)?;
    let marks_path = state_file(&dir, "curated-items.json")?;
    let passes_path = state_file(&dir, "curated.json")?;
    let (Ok(marks), Ok(passes)) = (Marks::read(call.env), Passes::read(call.env)) else {
        return defer_unported("a state file only Python's json reads");
    };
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
    Ok(done(
        stdout,
        commit_pass(git.as_ref(), call, commit, sync),
        0,
    ))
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
            return defer_unported("a store path Python cannot stat");
        }
        if !git.exists() {
            if std::fs::symlink_metadata(&git).is_ok() {
                return defer_unported("a .git that is a link to nothing");
            }
            return Ok(None);
        }
        let runner = point::decide(store, call.env, commit.judge).or_else(defer_unported)?;
        if let Some(why) = trim::unread(store, commit.now) {
            return defer_unported(why);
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
    point::start_sync(git.store, call.env, &git.runner, commit.started).or_else(defer_unported)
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
