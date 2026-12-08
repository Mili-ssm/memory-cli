//! `mem settle pending [--json]` (`commands/memory/settle.py::_settle_pending`, `settle/verdicts.py`): the pairs a
//! settle run is asked to judge, and the state the look at the queue leaves in `.settle-state.json`.
//!
//! Python takes `.settle-lock` without waiting, loads the state (writing it on first use, after the settle lines
//! of the store's `.gitignore` when a `.git` is there), loads the memories, finds the pairs and writes the state
//! again. The port does the same writes in the same order. Everything it cannot match (a state or `.gitignore` it
//! does not read as Python does, a lock it cannot open) is [`Outcome::Defer`], and the whole decision is made from
//! a read before the lock is opened, so a deferral leaves nothing behind. The memories and the state are read again
//! under the lock, as Python reads them there; a change in between that the port cannot handle defers too, and the
//! lock file left is the one Python takes.
//!
//! No usage line, no store write lock, and `time.time()` is the wall clock: `MEM_TEST_NOW` does not reach it.

mod found;
mod state;
#[cfg(test)]
mod tests;

use crate::config::Env;
use crate::files::{is_dir, is_link};
use crate::memories::search::Folders;
use crate::memories::{Outcome, Scope, defer, done, in_read_only_store, load_memories};
use crate::platform::{locks, safe_io};
use crate::py::{splitlines, universal_newlines};
use found::{Found, pair_key, pending, sides, unjudged};
use state::{Json, State, Unreadable, sorted_unique};
use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const STATE_NAME: &str = ".settle-state.json";
const LOCK_NAME: &str = ".settle-lock";
/// `commit.SETTLE_FILES` and the merge scratch files: what `ensure_ignored` adds to a store's `.gitignore`.
const IGNORED: [&str; 4] = [
    ".settle-log",
    ".settle-state.json",
    ".settle-lock",
    ".merge_file_*",
];
const READ_ONLY: &str =
    "mem: the memories folder is inside the store, which is read-only: it has no mem-store.yaml.\n";
const BUSY: &str =
    "mem: another mem settle command is running: nothing was changed, try again later\n";
const NOT_READ: &str = "a settle state or .gitignore this port does not read as Python does";

/// What `mem settle pending` is asked from.
pub struct Request<'a> {
    pub env: &'a Env,
    /// The store named by `--root` or the environment, when it is a folder.
    pub store: Option<&'a Path>,
    /// Today as `YYYY-MM-DD`.
    pub today: &'a str,
    /// `time.time()`.
    pub now: f64,
    /// `--json`.
    pub json: bool,
}

/// What the look at the queue does: the lines to add to a `.gitignore`, the states to write in order, and what it
/// prints.
struct Plan {
    ignore: Option<(PathBuf, String)>,
    states: Vec<String>,
    stdout: String,
}

/// Runs the command. A deferral leaves no file or folder behind, except when the memories changed under the lock
/// (then the lock file).
#[must_use]
pub fn settle_pending(request: &Request) -> Outcome {
    match answer(request) {
        Ok(outcome) | Err(outcome) => outcome,
    }
}

fn answer(request: &Request) -> Result<Outcome, Outcome> {
    let unsupported = |_| Outcome::Defer("a location Python resolves differently".to_owned());
    let folders = Folders::new(request.env).map_err(unsupported)?;
    let folder = folders.memories_root(request.store).map_err(unsupported)?;
    let Some(folder) = folder.filter(|folder| is_dir(folder)) else {
        return Ok(done(String::new(), String::new(), 0)); // `_settle_missing_folder`
    };
    if in_read_only_store(request.store, &[&folder]) {
        return Ok(done(String::new(), READ_ONLY.to_owned(), 2));
    }
    plan(&folder, request)?;
    let Ok(lock) = locks::open_lock(&folder.join(LOCK_NAME), 0o600) else {
        return defer("a settle lock Python words the failure of");
    };
    match locks::try_lock(&lock, false) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::WouldBlock => {
            locks::release(lock);
            return Ok(done(String::new(), BUSY.to_owned(), 2));
        }
        Err(_) => {
            locks::release(lock);
            return defer("a settle lock that cannot be taken");
        }
    }
    let outcome = under_lock(&folder, request);
    locks::release(lock);
    outcome
}

/// What Python does with the lock held: read again, write, print.
fn under_lock(folder: &Path, request: &Request) -> Result<Outcome, Outcome> {
    let plan = plan(folder, request)?;
    if write(folder, &plan).is_err() {
        return defer("a write Python words the failure of");
    }
    Ok(done(plan.stdout, String::new(), 0))
}

fn write(folder: &Path, plan: &Plan) -> std::io::Result<()> {
    if let Some((path, text)) = &plan.ignore {
        safe_io::append_text(path, text)?;
    }
    for state in &plan.states {
        safe_io::replace_file(&folder.join(STATE_NAME), state.as_bytes(), Some(0o600))?;
    }
    Ok(())
}

/// The state file: the state, or the first use when there is no file.
enum Stored {
    Existing(State),
    FirstUse,
}

fn read_state(folder: &Path) -> Result<Stored, Outcome> {
    let path = folder.join(STATE_NAME);
    if is_link(&path) {
        return defer("a settle state that is a symlink");
    }
    match std::fs::metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Stored::FirstUse),
        Err(_) => return defer(NOT_READ),
        Ok(_) => {}
    }
    let text = std::fs::read(&path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok());
    let Some(text) = text else {
        return defer(NOT_READ);
    };
    match State::parse(&universal_newlines(&text)) {
        Ok(state) => Ok(Stored::Existing(state)),
        Err(Unreadable) => defer(NOT_READ),
    }
}

/// The `.gitignore` append of `_ensure_ignored`: the store (the memories folder or its parent) that holds a
/// `.git`, with the settle lines its `.gitignore` lacks.
fn ignore_append(folder: &Path) -> Result<Option<(PathBuf, String)>, Outcome> {
    let parent = folder.parent().map(Path::to_path_buf);
    let Some(store) = std::iter::once(folder.to_path_buf())
        .chain(parent)
        .find(|candidate| candidate.join(".git").exists())
    else {
        return Ok(None);
    };
    let path = store.join(".gitignore");
    if is_link(&path) {
        return defer(NOT_READ);
    }
    let text = match std::fs::read(&path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => universal_newlines(&text),
            Err(_) => return defer(NOT_READ),
        },
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(_) => return defer(NOT_READ),
    };
    let have = splitlines(&text);
    let missing: Vec<&str> = IGNORED
        .into_iter()
        .filter(|line| !have.contains(line))
        .collect();
    if missing.is_empty() {
        return Ok(None);
    }
    let prefix = if !have.is_empty() && !text.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    let lines = missing.join("\n");
    Ok(Some((path, format!("{prefix}{lines}\n"))))
}

/// The decision from what is on disk: the writes in Python's order and the answer.
fn plan(folder: &Path, request: &Request) -> Result<Plan, Outcome> {
    let memories = load_memories(folder, Scope::Global);
    let (mut state, ignore, mut states) = match read_state(folder)? {
        Stored::Existing(state) => (state, None, Vec::new()),
        Stored::FirstUse => {
            let judged = unjudged(&memories, &HashSet::new());
            let state = State::first_use(&judged);
            (state.clone(), ignore_append(folder)?, vec![state.dumps()])
        }
    };
    let judged: HashSet<&str> = state.judged().into_iter().collect();
    let found = pending(&memories, &judged, request.today);
    let fresh = unjudged(&memories, &judged);
    let offered = offer(&state, &found, fresh, request.now)?;
    for (key, value) in offered {
        state.set(key, value);
    }
    states.push(state.dumps());
    let stdout = if request.json {
        found::json(&found)
    } else {
        found::text(&found)
    };
    Ok(Plan {
        ignore,
        states,
        stdout,
    })
}

/// `offer`: the keys the look at the queue sets, in Python's order.
fn offer(
    state: &State,
    found: &[Found],
    unjudged: Vec<String>,
    now: f64,
) -> Result<Vec<(&'static str, Json)>, Outcome> {
    if found.is_empty() {
        let judged = state.judged().into_iter().map(str::to_owned);
        let all = sorted_unique(judged.chain(unjudged).collect());
        return Ok(vec![
            ("judged", Json::strings(all)),
            ("offered", Json::Null),
            ("offered_pairs", Json::Null),
            ("offers", Json::Obj(Vec::new())),
            ("last_apply", Json::Float(now)),
        ]);
    }
    let before = match state.get("offers") {
        None | Some(Json::Null) => &[][..],
        Some(Json::Obj(pairs)) => pairs.as_slice(),
        Some(_) => return defer("offers that are not a table of counts"),
    };
    let mut offers = Vec::new();
    for pair in found {
        let key = pair_key(&pair.a, &pair.b);
        let count = match before.iter().find(|(name, _)| *name == key) {
            None => 0,
            Some((_, Json::Int(count))) => *count,
            Some(_) => return defer("an offer count that is not an integer"),
        };
        let Some(next) = count.checked_add(1) else {
            return defer("an offer count too large");
        };
        offers.push((key, Json::Int(next)));
    }
    let pairs = found.iter().map(|pair| {
        let (first, second) = sides(&pair.a, &pair.b);
        Json::strings([first, second])
    });
    Ok(vec![
        ("offered", Json::strings(unjudged)),
        ("offered_pairs", Json::List(pairs.collect())),
        ("offers", Json::Obj(offers)),
    ])
}
