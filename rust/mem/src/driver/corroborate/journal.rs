//! The undo record of one run (`corroborate/state.py::Journal`): before an action the files it may change are read,
//! after it each one that changed gets a row in `journal.jsonl`, and the first change to a file that existed saves
//! its text from before under `before/`, written before the row.
//!
//! A row that says "created" makes undo remove the file, so before an action only a file or folder that is not there
//! counts as absent: one that cannot be read is an error, and the action must not run.

use crate::driver::{Step, os};
use mem_core::platform::file_journal::sha256_hex;
use mem_core::platform::files::{self, OpenFlags};
use mem_core::platform::modes;
use mem_core::py::PyError;
use mem_core::py::json::Mode;
use mem_core::py::json::value::PyValue;
use sha1::{Digest as _, Sha1};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};

/// `CURATION_LOG`: an action may log the text it replaces beside the file.
const CURATION_LOG: &str = ".curation-log";
const PRIVATE_FILE_MODE: u32 = 0o600;

/// The files watched over one action, with their text before it.
pub struct Watched {
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
    /// The folder [`watch_folder`] listed: only then is a record that appears there one the action created.
    folder: Option<PathBuf>,
}

/// `str(Path(path))`: the text of a path as pathlib holds it.
pub(super) fn as_python(path: &Path) -> PathBuf {
    let kept: PathBuf = path
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    if kept.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        kept
    }
}

/// `Journal.before_name`: the name of the saved copy of `path`.
pub(super) fn before_name(path: &str) -> String {
    format!("{:.16x}", Sha1::digest(path.as_bytes()))
}

/// `state.digest`: the hash a row holds, none for an absent file.
pub(super) fn digest(data: Option<&[u8]>) -> Option<String> {
    data.map(sha256_hex)
}

/// `state.read_bytes`: the content, none for a file that cannot be read.
pub(super) fn read_bytes(path: &Path) -> Option<Vec<u8>> {
    fs::read(path).ok()
}

/// `jobs.write_private`: never follows a link at `path`; the mode is set before anything is written.
pub(super) fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let flags = OpenFlags {
        read: false,
        write: true,
        create: true,
        truncate: true,
        ..OpenFlags::READ
    };
    let mut file = files::open_nofollow(path, flags.with_mode(PRIVATE_FILE_MODE))?;
    modes::chmod_file(&file, PRIVATE_FILE_MODE)?;
    file.write_all(data)
}

/// `found`, none where the file or folder is not there.
fn present<T>(found: io::Result<T>) -> io::Result<Option<T>> {
    match found {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The text of `path`, none where nothing is there; a link to nothing is there.
fn text_of(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let text = present(fs::read(path))?;
    if text.is_none() && fs::symlink_metadata(path).is_ok() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(text)
}

/// The `.md` files of `folder`, sorted; none for a folder that is not there.
fn lessons(folder: &Path) -> Result<Vec<PathBuf>, PyError> {
    let mut found = Vec::new();
    for entry in present(fs::read_dir(folder))
        .map_err(os(folder))?
        .into_iter()
        .flatten()
    {
        let path = entry.map_err(os(folder))?.path();
        if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".md"))
        {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

fn add(watched: &mut Watched, path: PathBuf) -> Result<(), PyError> {
    if !watched.files.iter().any(|(known, _)| *known == path) {
        let text = text_of(&path).map_err(os(&path))?;
        watched.files.push((path, text));
    }
    Ok(())
}

/// `Journal.watch`: `paths` and the curation log beside each.
///
/// # Errors
/// One of them is there and cannot be read.
pub fn watch(paths: &[PathBuf]) -> Result<Watched, PyError> {
    let mut watched = Watched {
        files: Vec::new(),
        folder: None,
    };
    for path in paths {
        add(&mut watched, as_python(path))?;
    }
    let logs: Vec<PathBuf> = watched
        .files
        .iter()
        .filter_map(|(path, _)| Some(path.parent()?.join(CURATION_LOG)))
        .collect();
    for log in logs {
        add(&mut watched, as_python(&log))?;
    }
    Ok(watched)
}

/// `Journal.watch_folder`: every record of `folder` and its curation log.
///
/// # Errors
/// The folder or one of the files is there and cannot be read.
pub fn watch_folder(folder: &Path) -> Result<Watched, PyError> {
    let mut watched = watch(&lessons(folder)?)?;
    add(&mut watched, as_python(&folder.join(CURATION_LOG)))?;
    watched.folder = Some(folder.to_path_buf());
    Ok(watched)
}

/// The journal of the run folder `run`, which exists.
pub struct Journal {
    run: PathBuf,
    /// file -> created by this run
    seen: HashMap<String, bool>,
}

impl Journal {
    #[must_use]
    pub fn new(run: &Path) -> Self {
        Self {
            run: run.to_path_buf(),
            seen: HashMap::new(),
        }
    }

    /// `Journal.commit`: journals every watched file that changed; after [`watch_folder`], the records that appeared
    /// in the folder count as created.
    ///
    /// # Errors
    /// The saved copy or the row cannot be written, a path is not UTF-8, or the folder cannot be listed (once the
    /// files already watched have their rows).
    pub fn commit(&mut self, action: &str, mut before: Watched) -> Result<(), PyError> {
        let (appeared, unlisted) = match before.folder.take().map(|f| lessons(&f)) {
            Some(Ok(found)) => (found, None),
            Some(Err(error)) => (Vec::new(), Some(error)),
            None => (Vec::new(), None),
        };
        for path in appeared {
            let path = as_python(&path);
            if !before.files.iter().any(|(known, _)| *known == path) {
                before.files.push((path, None));
            }
        }
        for (path, old) in before.files {
            // a file that cannot be read now gets a row with no hash: undo then refuses instead of passing over it
            let now = text_of(&path).map_err(|_| ());
            if now.as_ref() != Ok(&old) {
                let now = now.ok().flatten();
                self.record(action, &path, old.as_deref(), now.as_deref())?;
            }
        }
        unlisted.map_or(Ok(()), Err)
    }

    fn record(
        &mut self,
        action: &str,
        path: &Path,
        old: Option<&[u8]>,
        now: Option<&[u8]>,
    ) -> Step<()> {
        let Some(key) = path.to_str() else {
            return Err(PyError::new(
                "UnicodeEncodeError",
                "a path that is not UTF-8",
            ));
        };
        let created = if let Some(&created) = self.seen.get(key) {
            created
        } else {
            if let Some(text) = old {
                let folder = self.run.join("before");
                files::private_dir(&folder).map_err(os(&folder))?;
                let copy = folder.join(before_name(key));
                write_private(&copy, text).map_err(os(&copy))?;
            }
            self.seen.insert(key.to_owned(), old.is_none());
            old.is_none()
        };
        let text = |value: &str| PyValue::Str(value.to_owned());
        let row = [
            ("action".to_owned(), text(action)),
            ("file".to_owned(), text(key)),
            ("created".to_owned(), PyValue::Bool(created)),
            (
                "hash".to_owned(),
                digest(now).map_or(PyValue::Null, PyValue::Str),
            ),
        ];
        let line = format!("{}\n", PyValue::dumps_pairs(&row, Mode::Utf8));
        let journal = self.run.join("journal.jsonl");
        let mut options = fs::OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, PRIVATE_FILE_MODE);
        options
            .open(&journal)
            .and_then(|mut file| file.write_all(line.as_bytes()))
            .map_err(os(&journal))
    }
}

#[cfg(test)]
mod tests;
