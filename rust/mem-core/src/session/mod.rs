//! The notice lines of the session start text (`commands/hooks.py::_session_text` up to the counts and the rules):
//! the failures of the background runs, the settled line, the files a project left behind, its parents and
//! children, and the store's history, sync and review lines.
//!
//! Reads only. Where Python would write (the day's due-count cache, the registry while it resolves a link) or print
//! a line, the answer is [`Unsupported`] and the caller hands the command to Python.

mod index;
mod project;
pub mod register;
mod status;
mod store;

pub use index::{Index, session_index};

use crate::config::{Env, data_dir};
use crate::files::is_dir;
use crate::memories::search::Folders;
pub use crate::memories::search::Unsupported;
use crate::py;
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

/// `time.time()`, or `MEM_TEST_NOW` seconds when `MEM_TEST_CLOCK=1` pins it (a test-only override, like `MEM_TODAY`).
#[must_use]
pub fn now(env: &Env) -> f64 {
    let pinned = env
        .get("MEM_TEST_NOW")
        .filter(|_| env.get("MEM_TEST_CLOCK") == Some("1"))
        .and_then(py::float);
    pinned.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    })
}

/// # Errors
/// [`Unsupported`] for a case Python must answer.
pub fn notices(request: &Request) -> Result<Notices, Unsupported> {
    let env = request.env;
    let folders = Folders::new(env)?;
    let project = folders.project_root(request.cwd, None)?;
    let store_dir = request.store.filter(|s| is_dir(s));
    let memories = folders.memories_root(store_dir)?;
    let data = data_dir(env);
    let (data, now) = (data.as_deref(), request.now);

    let mut lines: Vec<String> = [
        status::auto_line(data, request.store, now)?,
        status::settle_line(data, request.store, now)?,
        status::capture_line(data, now)?,
        status::corroborate_line(data, now)?,
        status::settled_line(memories.as_deref())?,
    ]
    .into_iter()
    .flatten()
    .collect();

    if let Some(project) = &project {
        // A linked folder that cannot be reached leaves out the project's leftovers only; the relatives stay
        let folder = folders.reachable_memory_folder(project)?;
        if let Some(folder) = &folder {
            lines.extend(project::leftovers_line(project, folder)?);
        }
        lines.extend(project::parents_line(&folders, request.cwd)?);
        lines.extend(project::children_line(&folders, project)?);
    }
    let store_due = match store_dir {
        Some(store) => store::due_lines(store, request.today, data, env, now)?,
        None => Vec::new(),
    };
    Ok(Notices {
        notice: (!lines.is_empty()).then(|| lines.join("\n")),
        store_due,
    })
}
