//! Mirrors `memory_cli/commands/admin.py` (`cmd_init`, `_init_store`, `_init_store_check`, `_init_store_create`).
//!
//! `mem init [FOLDER]`: make the folder (the default store without one) a writable store, as Python does: the
//! folders, the four templates, `mem-store.yaml` and `topics.yaml` of what is missing, then the forbidden-terms list
//! of the machine. Everything else goes to `mem-py` unchanged, before any side effect: `--root`, an option, an empty
//! folder or one that starts with a dash, a folder that is not text, `~user`, no folder to default to, a Windows UNC or
//! `\\?\` folder, the protocol and clock environments. From the first write on nothing is handed over: a failing write ends the
//! call as Python does (`mem: {error}`, exit 2), because Python refuses a folder that holds part of a store.
//!
//! The templates come from the binary (embedded from `memory_cli/templates/` at build time), not from the installed
//! package: same names and content, but not the permission bits and times `copytree` copied (owner ruling 2026-12-11).

mod create;
mod plan;
mod pytext;

use crate::cli;
use crate::cli::{Handled, OrDefer};
use create::create;
use mem_core::config::{self, Env};
use mem_core::memories::make_terms_list;
use plan::{Kind, Seen, Verdict, decide, normalize, normalize_windows};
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
            .filter(|text| !cli::is_option(text))
            .map(Target::Named),
        _ => None,
    }
}

/// `str(Path(raw))` on this system; `None` for a Windows form this port does not spell.
fn printed(raw: &str) -> Option<String> {
    if cfg!(windows) {
        normalize_windows(raw)
    } else {
        Some(normalize(raw))
    }
}

/// The folder as printed; `None` when it cannot be resolved.
fn folder_text(target: Target, env: &Env) -> Option<String> {
    let raw = match target {
        Target::Named(word) => word.to_owned(),
        Target::Default => config::default_store_path_for(cfg!(windows), env)?
            .to_str()?
            .to_owned(),
    };
    let expanded = config::expand_user(&printed(&raw)?, env).ok()?;
    printed(expanded.to_str()?)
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
pub(crate) fn run(args: &[OsString]) -> Handled {
    let (_root, rest) = cli::split_args(args, &["init"]).or_not_mine()?;
    let target = parse(rest).or_unparsed(&["init"], rest)?;
    let env = Env::from_process();
    let Some(text) = folder_text(target, &env) else {
        return Ok(cli::refuse(
            "the store folder cannot be resolved: give \"mem init\" a full path.",
        ));
    };
    let folder = PathBuf::from(&text);
    let Some(seen) = look(&folder) else {
        return Ok(cli::refuse(&format!(
            "cannot read the folder {text}: check its permissions."
        )));
    };
    let (stdout, stderr, code) = match decide(&text, &seen) {
        Verdict::Refuse(message) => (String::new(), format!("mem: {message}\n"), 2),
        Verdict::Existing => (format!("{text}\n"), String::new(), 0),
        Verdict::Create => match create(&folder) {
            Ok(()) => (format!("{text}\n"), String::new(), 0),
            Err(message) => (String::new(), format!("mem: {message}\n"), 2),
        },
    };
    if code == 0 {
        let _ = ensure_terms_list(&env);
    }
    Ok(cli::finish(stdout.as_bytes(), stderr.as_bytes(), code))
}
