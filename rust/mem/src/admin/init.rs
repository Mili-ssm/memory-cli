//! Mirrors `memory_cli/commands/admin.py` (`cmd_init`, `_init_store`, `_init_store_check`, `_init_store_create`).
//!
//! `mem init [FOLDER]`: make the folder (the default store without one) a writable store, as Python does: the
//! folders, the four templates, `mem-store.yaml` and `topics.yaml` of what is missing, then the forbidden-terms list
//! of the machine. Everything else goes to `mem-py` unchanged, before any side effect: `--root`, an option, an empty
//! folder or one that starts with a dash, a folder that is not text, `~user`, no folder to default to, Windows, the
//! sandbox, protocol and clock environments, and an installation whose templates folder cannot be found exactly
//! (`installation`; an editable install). From the first write on nothing is handed over: a failing write ends the
//! call as Python does (`mem: {error}`, exit 2), because Python refuses a folder that holds part of a store.
//!
//! The templates are copied from the installed package with `copytree`'s result: bytes, permission bits and times.

mod create;
mod plan;
mod pytext;

use crate::cli;
use crate::installation;
use create::{Source, create};
use mem_core::config::{self, Env};
use mem_core::memories::make_terms_list;
use plan::{Kind, Seen, Verdict, decide, normalize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The folder the call names.
#[derive(Clone, Copy)]
enum Target<'a> {
    Default,
    Named(&'a str),
}

/// The folder word, or `None` for any other shape.
fn parse(rest: &[OsString]) -> Option<Target<'_>> {
    match rest {
        [] => Some(Target::Default),
        [folder] => folder
            .to_str()
            .filter(|text| !text.is_empty() && !text.starts_with('-'))
            .map(Target::Named),
        _ => None,
    }
}

/// The folder as Python prints it; `None` when this port cannot say.
fn folder_text(target: Target, env: &Env) -> Option<String> {
    let raw = match target {
        Target::Named(word) => word.to_owned(),
        Target::Default => config::default_store_path_for(false, env)?
            .to_str()?
            .to_owned(),
    };
    let expanded = config::expand_user(&normalize(&raw), env).ok()?;
    Some(normalize(expanded.to_str()?))
}

fn look(folder: &Path) -> Option<Seen> {
    let kind = if folder.is_dir() {
        let names = std::fs::read_dir(folder)
            .ok()?
            .map(|entry| entry.map(|e| e.file_name()))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        Kind::Folder(names)
    } else if folder.exists() {
        Kind::Other
    } else {
        Kind::Missing
    };
    Some(Seen {
        kind,
        marker: folder.join(config::STORE_MARKER).is_file(),
        holds_notes: ["literature", "knowledge", "research", "topics.yaml"]
            .iter()
            .any(|name| folder.join(name).exists()),
    })
}

/// `ensure_terms_file`: the list of the machine, made when missing; the caller ignores a failure, as Python does.
fn ensure_terms_list(env: &Env) -> std::io::Result<()> {
    let Some(path) = config::config_dir(env).map(|dir| dir.join("forbidden-terms")) else {
        return Ok(());
    };
    if path.exists() {
        return Ok(());
    }
    make_terms_list(&path)
}

/// Runs `mem init` and returns its exit code; `None` when the call is not one this binary answers by itself.
pub(crate) fn run(args: &[OsString]) -> Option<i32> {
    let (root_arg, rest) = cli::split_args(args, &["init"])?;
    let target = parse(rest).filter(|_| root_arg.is_none())?;
    let env = Env::from_process();
    if cfg!(windows) || cli::defers_for_sandbox_clock_or_protocol(&env) {
        return None;
    }
    let text = folder_text(target, &env)?;
    let folder = PathBuf::from(&text);
    let (stdout, stderr, code) = match decide(&text, &look(&folder)?) {
        Verdict::Refuse(message) => (String::new(), format!("mem: {message}\n"), 2),
        Verdict::Existing => (format!("{text}\n"), String::new(), 0),
        Verdict::Create => {
            // the installed templates are learned now, before any write: unknown, the call goes to Python
            let source = if folder.join("templates").exists() {
                None
            } else {
                Some(Source::find(&installation::install(&env)?)?)
            };
            match create(&folder, source.as_ref()) {
                Ok(()) => (format!("{text}\n"), String::new(), 0),
                Err(message) => (String::new(), format!("mem: {message}\n"), 2),
            }
        }
    };
    if code == 0 {
        let _ = ensure_terms_list(&env);
    }
    Some(
        cli::emit(stdout.as_bytes(), stderr.as_bytes())
            .err()
            .unwrap_or(code),
    )
}
