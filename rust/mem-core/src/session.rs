//! The notice lines of the session start text (`commands/hooks.py::_session_text` up to the counts and the rules):
//! the failures of the background runs, the settled line, the files a project left behind, its parents and
//! children, and the store's history, sync and review lines.
//!
//! Reads only: a write Python makes comes back as a plan for the caller to perform (the day's due-count cache,
//! [`DueCache`]). A part that cannot be built (a strange file, a broken `workspace.toml`) is left out, with one line
//! in the notice that says so, and the rest of the text is built.

pub mod compact_log;
pub mod handoff;
mod index;
mod project;
pub mod settle;
pub mod signal;
mod status;
mod store;

pub use index::{Index, Started, fixed_rules, session_start};
pub use status::store_dir;
pub use store::DueCache;

use crate::config::{Env, data_dir};
use crate::files::is_dir;
pub use crate::memories::Unsupported;
use crate::memories::search::Folders;
use crate::platform::sandbox;
use std::path::Path;

/// What a session start is asked from.
pub struct Request<'a> {
    /// The working folder.
    pub cwd: &'a Path,
    pub env: &'a Env,
    /// The store named by `--root`, when it is one.
    pub store: Option<&'a Path>,
    /// Today as `YYYY-MM-DD`.
    pub today: &'a str,
    /// `time.time()`.
    pub now: f64,
}

/// The notice lines, as `_session_text` joins them, and the store's lines.
#[derive(Debug, PartialEq, Eq)]
pub struct Notices {
    pub notice: Option<String>,
    pub store_due: Vec<String>,
}

/// The notices of a read-only caller: a miss of the due-count cache, which it cannot write, is [`Unsupported`].
///
/// # Errors
/// [`Unsupported`] for a missing or stale due-count cache, and where the locations cannot be read at all.
pub fn notices(request: &Request) -> Result<Notices, Unsupported> {
    match notices_with_write(request)? {
        (_, Some(_)) => Err(Unsupported::new(
            "the due-count cache is missing or stale: Python writes it",
        )),
        (found, None) => Ok(found),
    }
}

/// The value of a part of the text, or `None` with a line in `left_out` saying why the part is missing.
fn part<T>(left_out: &mut Vec<String>, what: &str, found: Result<T, Unsupported>) -> Option<T> {
    found
        .map_err(|why| left_out.push(format!("memory: left out {what}: {}.", why.0)))
        .ok()
}

/// [`notices`], with the write of the due-count cache Python makes on a miss, for the caller to perform.
///
/// # Errors
/// [`Unsupported`] where the locations cannot be read at all.
fn notices_with_write(request: &Request) -> Result<(Notices, Option<DueCache>), Unsupported> {
    let env = request.env;
    let folders = Folders::new(env, sandbox::active(env))?;
    let mut left_out = Vec::new();
    let out = &mut left_out;
    let project = part(
        out,
        "this project's memories and lines",
        folders.project_root(request.cwd, None),
    )
    .flatten();
    let store_dir = request.store.filter(|s| is_dir(s));
    let memories = part(out, "the global memories", folders.memories_root(store_dir)).flatten();
    let data = data_dir(env);
    let (data, now) = (data.as_deref(), request.now);

    let mut lines: Vec<String> = [
        (
            "the curation status",
            status::auto_line(data, request.store, now),
        ),
        (
            "the settling status",
            status::settle_line(data, request.store, now),
        ),
        ("the capture status", status::capture_line(data, now)),
        (
            "the corroboration status",
            status::corroborate_line(data, now),
        ),
        (
            "the settled line",
            status::settled_line(memories.as_deref()),
        ),
    ]
    .into_iter()
    .filter_map(|(what, line)| part(out, what, line).flatten())
    .collect();

    if let Some(project) = &project {
        // A linked folder that cannot be reached leaves out the project's leftovers only; the relatives stay
        let folder = part(
            out,
            "this project's memories",
            folders.reachable_memory_folder(project),
        )
        .flatten();
        if let Some(folder) = &folder {
            lines.extend(project::leftovers_line(project, folder));
        }
        let parents = project::parents_line(&folders, request.cwd);
        lines.extend(part(out, "the parent projects", parents).flatten());
        let children = project::children_line(&folders, project);
        lines.extend(part(out, "the child projects", children).flatten());
    }
    let (store_due, write) = match store_dir {
        Some(store) => store::due_lines(store, request.today, data, env, now),
        None => (Vec::new(), None),
    };
    lines.append(&mut left_out);
    let found = Notices {
        notice: (!lines.is_empty()).then(|| lines.join("\n")),
        store_due,
    };
    Ok((found, write))
}
