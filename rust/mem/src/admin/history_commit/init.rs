//! `mem [--root ROOT] history init [STORE]` (`admin.py::_history_init_folder`, `_history_init`): make a writable
//! store a git repository (`mem_core::store_history::init`).
//!
//! Every refusal is decided from reads before the first write. A failure of a git step is answered as
//! `mem: history: <text>`, exit 1, after the steps before it.

use crate::cli;
use crate::cli::Handled;
use mem_core::config::{self, Env};
use mem_core::files::{self, decode_utf8};
use mem_core::py::universal_newlines;
use mem_core::store_history::commit::oversized;
use mem_core::store_history::git_run::Process;
use mem_core::store_history::init::{Init, ignore_append, run as init_store};
use mem_core::store_history::point::LOCK_WAIT;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// `_history_init_folder`: the store folder to turn into a repository, or the answer that refuses.
fn folder(word: Option<&str>, root_arg: Option<&str>, env: &Env) -> Result<PathBuf, Handled> {
    let folder = match word {
        Some(word) => match config::expand_user(word, env) {
            Ok(folder) => folder,
            Err(_) => {
                return Err(Ok(cli::refuse(&format!(
                    "the home folder of {word} cannot be found"
                ))));
            }
        },
        None => match cli::resolve_store(root_arg, env).map_err(Err)? {
            Some(root) => root,
            None => return Err(cli::refuse_no_store(env)),
        },
    };
    if files::stat_raises(&folder) {
        return Err(Ok(cli::refuse_unstated(&folder)));
    }
    let shown = cli::shown(&folder);
    if !folder.is_dir() {
        return Err(Ok(cli::refuse(&format!(
            "the store folder does not exist: {shown}"
        ))));
    }
    let marker = folder.join(config::STORE_MARKER);
    for path in [&marker, &folder.join(".git")] {
        if files::stat_raises(path) {
            return Err(Ok(cli::refuse_unstated(path)));
        }
    }
    if !files::is_file(&marker) {
        return Err(Ok(cli::refuse(&format!(
            "{shown} is read-only: it has no mem-store.yaml (create a store with \"mem init\")."
        ))));
    }
    if folder.join(".git").exists() {
        return Err(Ok(cli::refuse(&format!(
            "{shown} is a git repository already"
        ))));
    }
    Ok(folder)
}

/// The text `.gitignore` holds (universal newlines), `None` when there is no such file; `Err` says why it cannot be
/// added to.
fn gitignore(store: &Path) -> Result<Option<String>, &'static str> {
    let path = store.join(".gitignore");
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() => {
            let bytes = std::fs::read(&path).map_err(|_| "cannot be read")?;
            let text = decode_utf8(bytes).map_err(|_| "is not UTF-8 text")?;
            Ok(Some(universal_newlines(&text)))
        }
        _ => Err("is not a plain file"),
    }
}

/// Whether `.gitignore` can be opened for appending; the open writes nothing, so it is asked before the first git
/// step.
fn appendable(store: &Path) -> Result<(), &'static str> {
    let path = store.join(".gitignore");
    if path.exists()
        && std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .is_err()
    {
        return Err("cannot be written");
    }
    Ok(())
}

/// The refusal of a store's `.gitignore`, before anything is written.
fn refuse_gitignore(why: &str) -> i32 {
    cli::refuse(&format!(
        "history: the store's .gitignore {why}; fix or remove it and run \"mem history init\" again."
    ))
}

/// `time.time()`: the real clock, for the age of a left-over `index.lock`.
fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64())
}

/// Runs `history init`: the call's answer.
pub(super) fn run(word: Option<&str>, root_arg: Option<&str>) -> Handled {
    let env = Env::from_process();
    let store = match folder(word, root_arg, &env) {
        Ok(store) => store,
        Err(answer) => return answer,
    };
    let Some(runner) = Process::new(store.clone()) else {
        return Ok(cli::refuse("history: git is not on the PATH."));
    };
    if oversized(&store).is_none() {
        return Ok(cli::refuse(
            "history: a file name under the store is not UTF-8 text; rename it.",
        ));
    }
    let ignore = match gitignore(&store) {
        Ok(text) => ignore_append(text.as_deref()),
        Err(why) => return Ok(refuse_gitignore(why)),
    };
    if ignore.is_some()
        && let Err(why) = appendable(&store)
    {
        return Ok(refuse_gitignore(why));
    }
    let state = config::state_dir(&env);
    let request = Init {
        store: &store,
        ignore: ignore.as_deref(),
        now: unix_now(),
        state: state.as_deref(),
        lock_wait: LOCK_WAIT,
    };
    Ok(match init_store(&runner, &request) {
        Ok(commit) => cli::finish(
            format!("{}\n", commit.as_deref().unwrap_or("nothing to commit")).as_bytes(),
            b"",
            0,
        ),
        Err(text) => cli::finish(b"", format!("mem: history: {text}\n").as_bytes(), 1),
    })
}
