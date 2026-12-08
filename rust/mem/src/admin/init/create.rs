//! `_init_store_create`: the writes of `mem init`, in Python's order. Nothing here defers: once the first folder is
//! made, a failure ends the call the way Python does, with `mem: {error}` and exit 2 (`Err` holds that text).

use super::pytext::{copy_errors, os_error};
use crate::installation::Install;
use mem_core::config;
use mem_core::platform::safe_io::replace_file;
use std::ffi::OsString;
use std::fs::{File, FileTimes, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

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

/// The templates folder of the installed package, learned before the first write: the names of its files.
pub(super) struct Source {
    folder: PathBuf,
    names: Vec<OsString>,
}

impl Source {
    /// The folder of `install`, when it holds nothing but plain files (what `copytree` copies byte for byte);
    /// `None` otherwise, which the caller hands to Python.
    pub(super) fn find(install: &Install) -> Option<Self> {
        let folder = install.templates();
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&folder).ok()? {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            names.push(entry.file_name());
        }
        Some(Self { folder, names })
    }
}

/// `Path.mkdir(parents=True, exist_ok=True)`: the error names the path that failed.
fn make_parents(path: &Path) -> Result<(), (std::io::Error, PathBuf)> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            match path.parent().filter(|parent| *parent != path) {
                None => Err((error, path.to_owned())),
                Some(parent) => {
                    make_parents(parent)?;
                    make_folder(path)
                }
            }
        }
        Err(_) if path.is_dir() => Ok(()),
        Err(error) => Err((error, path.to_owned())),
    }
}

/// `Path.mkdir(exist_ok=True)`.
fn make_folder(path: &Path) -> Result<(), (std::io::Error, PathBuf)> {
    match std::fs::create_dir(path) {
        Err(_) if path.is_dir() => Ok(()),
        other => other.map_err(|error| (error, path.to_owned())),
    }
}

/// `shutil.copystat` of the permission bits and times.
fn copy_stat(from: &Path, to: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(from).map_err(|e| os_error(&e, from))?;
    let (accessed, modified) = (meta.accessed(), meta.modified());
    let times = FileTimes::new();
    let times = match (accessed, modified) {
        (Ok(a), Ok(m)) => times.set_accessed(a).set_modified(m),
        _ => times,
    };
    File::open(to)
        .and_then(|file| file.set_times(times))
        .map_err(|e| os_error(&e, to))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o7777;
        std::fs::set_permissions(to, std::fs::Permissions::from_mode(mode))
            .map_err(|e| os_error(&e, to))?;
    }
    Ok(())
}

/// `shutil.copy2` of one file: the bytes, then the mode and times of the source.
fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    let bytes = std::fs::read(from).map_err(|e| os_error(&e, from))?;
    let mut target = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(to)
        .map_err(|e| os_error(&e, to))?;
    target.write_all(&bytes).map_err(|e| os_error(&e, to))?;
    drop(target);
    copy_stat(from, to)
}

/// `shutil.copytree(source, target)`: an error on one file is kept and the rest is copied; all of them end the call
/// as one `shutil.Error`.
fn copy_templates(source: &Source, target: &Path) -> Result<(), String> {
    std::fs::create_dir(target).map_err(|e| os_error(&e, target))?;
    let mut errors = Vec::new();
    for name in &source.names {
        let (from, to) = (source.folder.join(name), target.join(name));
        if let Err(why) = copy_file(&from, &to) {
            errors.push((display(&from), display(&to), why));
        }
    }
    if let Err(why) = copy_stat(&source.folder, target) {
        errors.push((display(&source.folder), display(target), why));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(copy_errors(&errors))
    }
}

fn display(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Makes the folders, the templates and the two files of what is missing; what exists stays. `templates` is the
/// source of the copy, `Some` only when the folder had none at the decision.
pub(super) fn create(folder: &Path, templates: Option<&Source>) -> Result<(), String> {
    let wording = |(error, path): (std::io::Error, PathBuf)| os_error(&error, &path);
    make_parents(folder).map_err(wording)?;
    for name in FOLDERS {
        make_folder(&folder.join(name)).map_err(wording)?;
    }
    let target = folder.join("templates");
    if let Some(source) = templates.filter(|_| !target.exists()) {
        copy_templates(source, &target)?;
    }
    for (name, text) in FILES {
        let path = folder.join(name);
        if !path.exists() {
            // Python's temporary name is random: the message names the target's own beside it
            replace_file(&path, text.as_bytes(), None)
                .map_err(|e| os_error(&e, &folder.join(format!(".{name}.tmp"))))?;
        }
    }
    Ok(())
}
