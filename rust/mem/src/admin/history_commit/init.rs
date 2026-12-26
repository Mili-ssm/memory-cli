//! `mem [--root ROOT] history init [STORE]` (`admin.py::_history_init_folder`, `_history_init`): make a writable
//! store a git repository (`mem_core::store_history::init`).
//!
//! The refusals are Python's words, all decided from reads before the first write. What this port does not match
//! goes to `mem-py` before anything is written: a folder given with `~`, an empty or option-like word, no git on
//! `PATH`, a store path Python prints in another form, a name in the tree that is not text, and a `.gitignore` that
//! is not a plain UTF-8 file (a link, a folder, bytes Python cannot decode) or cannot be appended to. A failure of a
//! git step is answered with Python's words (`mem: history: <text>`, exit 1) after the steps before it, as in Python.

use crate::cli;
use crate::cli::{Handled, OrDefer};
use mem_core::config::{self, Env};
use mem_core::files::{self, decode_utf8};
use mem_core::memories::Deferral;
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
        return Err(cli::unported("a store path Python cannot stat"));
    }
    let Some(shown) = files::path_text(&folder) else {
        return Err(cli::unported("a store path Python cannot print"));
    };
    if !folder.is_dir() {
        return Err(Ok(cli::refuse(&format!(
            "the store folder does not exist: {shown}"
        ))));
    }
    let marker = folder.join(config::STORE_MARKER);
    if files::stat_raises(&marker) || files::stat_raises(&folder.join(".git")) {
        return Err(cli::unported("a store path Python cannot stat"));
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

/// The text `.gitignore` holds (universal newlines), `None` when there is no such file; `Err` when Python's read of
/// it is not one this port matches.
fn gitignore(store: &Path) -> Result<Option<String>, Deferral> {
    let path = store.join(".gitignore");
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() => {
            let bytes = std::fs::read(&path)
                .ok()
                .or_unported("a .gitignore this port cannot read")?;
            let text = decode_utf8(bytes)
                .ok()
                .or_unported("a .gitignore that is not UTF-8")?;
            Ok(Some(universal_newlines(&text)))
        }
        _ => cli::unported("a .gitignore that is not a plain file"),
    }
}

/// Python's append to `.gitignore` raises (a `PermissionError` traceback after `git init`) when the file is there and
/// cannot be opened for appending; the open writes nothing, so it is asked before the first git step.
fn appendable(store: &Path) -> Result<(), Deferral> {
    let path = store.join(".gitignore");
    if path.exists()
        && std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .is_err()
    {
        return cli::unported("a .gitignore that cannot be appended to");
    }
    Ok(())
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
    if files::path_text(&store).as_deref() != store.to_str() {
        return cli::unported("a store path Python prints in another form");
    }
    let runner = Process::new(store.clone());
    let Some(runner) = runner else {
        return cli::unported("a history init without git on PATH");
    };
    if oversized(&store).is_none() {
        return cli::unported("a name in the tree that is not text");
    }
    let ignore = ignore_append(gitignore(&store)?.as_deref());
    if ignore.is_some() {
        appendable(&store)?;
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
