//! Mirrors `memory_cli/commands/admin.py` (`cmd_init`, `_init_store`, `_init_store_check`, `_init_store_create`).
//!
//! `mem init [FOLDER]`: make the folder (the default store without one) a writable store, as Python does: the
//! folders, the four templates, `mem-store.yaml` and `topics.yaml` of what is missing, then the forbidden-terms list
//! of the machine. Everything else goes to `mem-py` unchanged, before any side effect: `--root`, an option, an empty
//! folder or one that starts with a dash, a folder that is not text, `~user`, no folder to default to, Windows, the
//! sandbox, protocol and clock environments. A write that fails is handed over too: the creation is idempotent
//! (what exists stays), so Python finishes it and words the error.
//!
//! The templates are the ones of the Python package, compiled in; they are written with the modes `copytree`
//! gives a package installed from a wheel (`0o644` files, `0o755` folder).

mod plan;

use crate::cli;
use mem_core::config::{self, Env};
use mem_core::memories::make_terms_list;
use mem_core::platform::safe_io::replace_file;
use plan::{Kind, Seen, Verdict, decide, normalize};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const TEMPLATES: [(&str, &[u8]); 4] = [
    (
        "knowledge.md",
        include_bytes!("../../../../memory_cli/templates/knowledge.md"),
    ),
    (
        "literature.md",
        include_bytes!("../../../../memory_cli/templates/literature.md"),
    ),
    (
        "research.md",
        include_bytes!("../../../../memory_cli/templates/research.md"),
    ),
    (
        "synthesis.md",
        include_bytes!("../../../../memory_cli/templates/synthesis.md"),
    ),
];
const FOLDERS: [&str; 5] = [
    "literature",
    "knowledge",
    "research",
    "memories",
    "syntheses",
];
const FILES: [(&str, &str); 2] = [
    (config::STORE_MARKER, "format: 1\n"),
    ("topics.yaml", "notes: {description: General notes}\n"),
];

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

fn make_folder(path: &Path) -> std::io::Result<()> {
    match std::fs::create_dir(path) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        other => other,
    }
}

#[cfg(unix)]
fn set_folder_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_folder_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Err(ErrorKind::Unsupported.into()) // `run` hands every call to Python there
}

fn copy_templates(folder: &Path) -> std::io::Result<()> {
    let target = folder.join("templates");
    std::fs::create_dir(&target)?;
    for (name, text) in TEMPLATES {
        replace_file(&target.join(name), text, Some(0o644))?;
    }
    set_folder_mode(&target, 0o755)
}

/// `_init_store_create`: the folders, the templates and the two files; what exists stays.
fn create(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    for name in FOLDERS {
        make_folder(&folder.join(name))?;
    }
    if !folder.join("templates").exists() {
        copy_templates(folder)?;
    }
    for (name, text) in FILES {
        let path = folder.join(name);
        if !path.exists() {
            replace_file(&path, text.as_bytes(), None)?;
        }
    }
    Ok(())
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
            create(&folder).ok()?;
            (format!("{text}\n"), String::new(), 0)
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
