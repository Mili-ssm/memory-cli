//! Private write-ahead rollback journals for interrupted file operations (`core/file_journal.py`).
//!
//! Callers hold [`FileJournal::locked`] for the whole operation. Concurrent writers that do not use the lock and
//! power loss are outside the journal's guarantees. Every error is a [`PyError`] with the class name and the text
//! of the Python exception, so a caller prints `mem: {message}` as Python does.
//!
//! `journal.json` is not byte-identical to Python's (compact JSON, `path`/`original`/`after` keys in struct order)
//! but has the same keys, types and base64 alphabet: either engine recovers from the other's journal.
//!
//! Differences from Python:
//! - A journal text Python reads and this port cannot word exactly is [`JournalError::OnlyPython`]: a file that is
//!   not UTF-8 or not JSON, a number out of `serde_json`'s range, and an `original` that is not strict base64
//!   (`binascii.Error` text changes between Python 3.12 and 3.15). The caller must not guess: rollback runs
//!   before any restore write, so Python can be asked to recover instead.
//! - `publish` takes typed bytes, so Python's `TypeError`s for a non-bytes original or replacement cannot occur.
//! - A failed `flock` carries no file name in Python and one here.
//! - Path comparison is exact; Windows compares case-insensitively through `pathlib`.

use super::safe_io::{self, SafeIoError};
use super::{files, locks};
use crate::files::{io_error, oserror_text};
use crate::py::PyError;
use crate::py::json::{self, OnlyPython};
use crate::py::repr::repr_str;
use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

/// `SPLIT_VERSION`: the journal format of file operations (version 1 is the import recovery journal).
pub const SPLIT_VERSION: i32 = 2;

/// `jobs.LOCK_NAME`: the run lock file of a private state folder.
const LOCK_NAME: &str = "run.lock";
const JOURNAL_NAME: &str = "journal.json";
const DIGEST_CHARS: usize = 64;

/// What the journal raises: a Python exception, or a journal text Python reads and this port cannot word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalError {
    Py(PyError),
    OnlyPython,
}

impl From<PyError> for JournalError {
    fn from(error: PyError) -> Self {
        Self::Py(error)
    }
}

impl From<OnlyPython> for JournalError {
    fn from(_: OnlyPython) -> Self {
        Self::OnlyPython
    }
}

/// One file of an operation: its contents before (`None` = absent) and after (`None` = deleted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    pub original: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}

#[derive(Serialize)]
struct Entry {
    path: String,
    original: Option<String>,
    after: Option<String>,
}

#[derive(Serialize)]
struct Document {
    version: i32,
    entries: Vec<Entry>,
}

/// What one journal row restores: the target, the original to put back and what it holds now. `diverged` is set
/// when it holds neither the original nor the replacement.
struct Restore {
    target: PathBuf,
    relative: String,
    diverged: bool,
    original: Option<Vec<u8>>,
    current: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct FileJournal {
    root: PathBuf,
    directory: String,
    version: i32,
    label: &'static str,
    folder: PathBuf,
    journal: PathBuf,
}

fn py_error(name: &'static str, message: impl Into<String>) -> JournalError {
    JournalError::Py(PyError::new(name, message))
}

fn value_error(message: impl Into<String>) -> JournalError {
    py_error("ValueError", message)
}

/// `io_error` with the class name Python gives `EISDIR` and `ENOTDIR`.
fn os_error(path: &Path, error: &io::Error) -> PyError {
    let mut mapped = io_error(path, error);
    mapped.name = match error.kind() {
        ErrorKind::IsADirectory => "IsADirectoryError",
        ErrorKind::NotADirectory => "NotADirectoryError",
        _ => mapped.name,
    };
    mapped
}

/// The `OSError` of `safe_io.replace_file`: `tempfile` wraps its errors without an errno, and Python names the
/// temporary file for the failures that carry one.
fn replace_error(path: &Path, error: &io::Error) -> PyError {
    let mut mapped = os_error(path, error);
    if error.raw_os_error().is_none() {
        mapped.message = oserror_text(error);
    }
    mapped
}

fn unsafe_path(error: SafeIoError, path: &Path) -> PyError {
    match error {
        SafeIoError::Unsafe(text) | SafeIoError::TooLarge(text) => {
            PyError::new("UnsafePathError", text)
        }
        SafeIoError::Io(error) => os_error(path, &error),
    }
}

/// The parts of a path as `pathlib` keeps them: `.` and repeated separators are gone, `..` stays.
fn parts(path: &Path) -> Vec<Component<'_>> {
    path.components()
        .filter(|part| !matches!(part, Component::CurDir))
        .collect()
}

fn normalized(path: &Path) -> PathBuf {
    parts(path).into_iter().collect()
}

fn quoted(path: &Path) -> String {
    let mut text = String::new();
    repr_str(&mut text, &path.to_string_lossy());
    text
}

/// The lowercase hexadecimal SHA-256 of `data` (`hashlib.sha256(data).hexdigest()`).
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// Python's `base64.b64encode(..).decode("ascii")`: standard alphabet with padding.
fn encode(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// `base64.b64decode(text, validate=True)`: Python accepts non-zero trailing bits, `STANDARD` does not.
fn decode(text: &str) -> Result<Vec<u8>, JournalError> {
    if !text.is_ascii() {
        return Err(value_error(
            "string argument should contain only ASCII characters",
        ));
    }
    let engine = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
    );
    engine.decode(text).map_err(|_| JournalError::OnlyPython)
}

/// The Python type name `b64decode` quotes for an `original` that is not a string.
fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) if number.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// `data.get("version") == version` as Python compares: `2.0 == 2` and `True == 1`.
fn version_is(value: Option<&Value>, version: i32) -> bool {
    match value {
        Some(Value::Number(number)) => number.as_f64() == Some(f64::from(version)),
        Some(Value::Bool(flag)) => i32::from(*flag) == version,
        _ => false,
    }
}

impl FileJournal {
    /// # Errors
    /// `ValueError` for a root that is not absolute or holds `..`, a directory that is not one plain name, or a
    /// version other than 1 and 2.
    pub fn new(root: &Path, directory: &str, version: i32) -> Result<Self, PyError> {
        if !root.is_absolute() || root.components().any(|part| part == Component::ParentDir) {
            return Err(PyError::value(
                "journal root must be absolute and contained",
            ));
        }
        let plain = Path::new(directory)
            .file_name()
            .is_some_and(|name| name.to_str() == Some(directory));
        if directory.is_empty() || directory == "." || directory == ".." || !plain {
            return Err(PyError::value("invalid journal directory"));
        }
        if version != 1 && version != SPLIT_VERSION {
            return Err(PyError::value("invalid journal version"));
        }
        let folder = root.join(directory);
        Ok(Self {
            root: root.to_path_buf(),
            directory: directory.to_owned(),
            version,
            label: if version == 1 {
                "import recovery"
            } else {
                "file recovery"
            },
            journal: folder.join(JOURNAL_NAME),
            folder,
        })
    }

    #[must_use]
    pub fn journal_path(&self) -> &Path {
        &self.journal
    }

    fn check_journal(&self) -> Result<(), PyError> {
        let lock = self.folder.join(LOCK_NAME);
        for path in [&self.journal, &lock] {
            safe_io::refuse_symlink_chain(&self.root, path).map_err(|e| unsafe_path(e, path))?;
        }
        Ok(())
    }

    /// `locked()`: run `operation` holding the run lock of the journal's folder (made private if missing), which
    /// is released when it returns.
    ///
    /// # Errors
    /// The symlink refusal, `OSError` of the folder or lock file, `BlockingIOError` when another file operation or
    /// recovery holds the lock.
    pub fn locked<T>(&self, operation: impl FnOnce() -> T) -> Result<T, PyError> {
        self.check_journal()?;
        let lock = take_run_lock(&self.folder)?;
        let Some(lock) = lock else {
            return Err(PyError::new(
                "BlockingIOError",
                if self.version == 1 {
                    "another import or recovery is running"
                } else {
                    "another file operation or recovery is running"
                },
            ));
        };
        let result = operation();
        locks::release(lock);
        Ok(result)
    }

    /// # Errors
    /// The symlink refusal.
    pub fn pending(&self) -> Result<bool, PyError> {
        self.check_journal()?;
        Ok(self.journal.exists())
    }

    /// `_target`: the path under the root and its `as_posix` form.
    fn target(&self, path: &Path) -> Result<(PathBuf, String), PyError> {
        let invalid = |split: &str, plain: &str| {
            PyError::value(if self.version == 1 { split } else { plain })
        };
        if !path.is_absolute() {
            return Err(invalid(
                "import path must be absolute",
                "file path must be absolute",
            ));
        }
        let Ok(below) = path.strip_prefix(&self.root) else {
            return Err(PyError::value(format!(
                "{} is not in the subpath of {}",
                quoted(&normalized(path)),
                quoted(&self.root)
            )));
        };
        let Some(names) = parts(below)
            .iter()
            .map(|part| part.as_os_str().to_str().map(str::to_owned))
            .collect::<Option<Vec<String>>>()
        else {
            return Err(PyError::value(
                "file path must be UTF-8 (the journal cannot word it as Python does)",
            ));
        };
        if names.is_empty()
            || parts(below).contains(&Component::ParentDir)
            || names[0] == self.directory
        {
            return Err(invalid("invalid import path", "invalid file path"));
        }
        let target = self.root.join(below);
        safe_io::refuse_symlink_chain(&self.root, &target).map_err(|e| unsafe_path(e, &target))?;
        Ok((target, names.join("/")))
    }

    /// `read_original`: the bytes of a file under the root, `None` when it does not exist.
    ///
    /// # Errors
    /// The path refusals of `_target` and any `OSError` but a missing file.
    pub fn read_original(&self, path: &Path) -> Result<Option<Vec<u8>>, PyError> {
        let (target, _) = self.target(path)?;
        match std::fs::read(&target) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(os_error(&target, &error)),
        }
    }

    /// `publish`: write the journal of `changes`, after checking that every file still holds its original.
    ///
    /// Python takes a mapping, so a path is unique here too. Python journals a name that is not UTF-8 with
    /// `\udcXX` escapes, which this port cannot match: callers decide native vs Python before taking the lock and
    /// must defer such paths themselves.
    ///
    /// # Errors
    /// `FileExistsError` while a journal is pending, `ValueError` for a path outside the root, a path named twice
    /// or with a name that is not UTF-8, an import entry without a replacement, or
    /// `file changed before journal publication: REL`; any refusal or `OSError`.
    ///
    /// # Panics
    /// Never: the journal document always serializes.
    pub fn publish(&self, changes: &[Change]) -> Result<(), PyError> {
        if self.pending()? {
            return Err(PyError::new(
                "FileExistsError",
                format!("an {} journal already exists", self.label),
            ));
        }
        let mut entries: Vec<Entry> = Vec::with_capacity(changes.len());
        for change in changes {
            let (_, relative) = self.target(&change.path)?;
            if entries.iter().any(|entry| entry.path == relative) {
                return Err(PyError::value(format!(
                    "file named twice in one journal: {relative}"
                )));
            }
            if self.version == 1 && change.after.is_none() {
                return Err(PyError::value("invalid import recovery digest"));
            }
            if self.read_original(&change.path)? != change.original {
                return Err(PyError::value(format!(
                    "file changed before journal publication: {relative}"
                )));
            }
            entries.push(Entry {
                path: relative,
                original: change.original.as_deref().map(encode),
                after: change.after.as_deref().map(sha256_hex),
            });
        }
        self.check_journal()?;
        let document = Document {
            version: self.version,
            entries,
        };
        let text = serde_json::to_vec(&document).expect("a journal document serializes");
        safe_io::replace_file(&self.journal, &text, Some(0o600))
            .map_err(|error| replace_error(&self.journal, &error))
    }

    /// The journal as a JSON object of this journal's version.
    fn read_document(&self) -> Result<Map<String, Value>, JournalError> {
        let bytes = std::fs::read(&self.journal).map_err(|e| os_error(&self.journal, &e))?;
        let text = String::from_utf8(bytes).map_err(|_| JournalError::OnlyPython)?;
        let invalid = || value_error(format!("invalid {} journal", self.label));
        let Some(Value::Object(data)) = json::parse(&text)? else {
            // Python raises `JSONDecodeError` for text that is not JSON: its message is not reproduced.
            return match json::parse(&text)? {
                None => Err(JournalError::OnlyPython),
                Some(_) => Err(invalid()),
            };
        };
        if !version_is(data.get("version"), self.version)
            || !matches!(data.get("entries"), Some(Value::Array(_)))
        {
            return Err(invalid());
        }
        Ok(data)
    }

    /// One row of the journal as a `Restore`, after every check Python makes on it.
    fn restore_of(&self, row: &Value, seen: &mut Vec<String>) -> Result<Restore, JournalError> {
        let entry_error = || py_error("TypeError", format!("invalid {} entry", self.label));
        let Some(row) = row.as_object() else {
            return Err(entry_error());
        };
        let Some(Value::String(path)) = row.get("path") else {
            return Err(entry_error());
        };
        let (target, relative) = self.target(&self.root.join(path))?;
        if self.version == SPLIT_VERSION
            && (!row.contains_key("original") || seen.contains(&relative))
        {
            return Err(value_error(format!("invalid {} entry", self.label)));
        }
        seen.push(relative.clone());
        let original = match row.get("original") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(decode(text)?),
            Some(other) => {
                return Err(py_error(
                    "TypeError",
                    format!(
                        "argument should be a bytes-like object or ASCII string, not '{}'",
                        type_name(other)
                    ),
                ));
            }
        };
        let after = self.digest_of(row)?;
        let current = self.read_original(&target)?;
        let replacement_matches = match (&after, &current) {
            (None, current) => current.is_none(),
            (Some(digest), Some(current)) => sha256_hex(current) == *digest,
            (Some(_), None) => false,
        };
        Ok(Restore {
            diverged: current != original && !replacement_matches,
            target,
            relative,
            original,
            current,
        })
    }

    /// The `after` digest of a row (`None`: the replacement deletes the file), or `ValueError` when it is not one.
    fn digest_of(&self, row: &Map<String, Value>) -> Result<Option<String>, JournalError> {
        match row.get("after") {
            Some(Value::Null) if self.version == SPLIT_VERSION => Ok(None),
            Some(Value::String(digest)) if digest.chars().count() == DIGEST_CHARS => {
                Ok(Some(digest.clone()))
            }
            _ => Err(value_error(format!("invalid {} digest", self.label))),
        }
    }

    /// Every row of the journal as a `Restore`: all the reading `rollback` does before its first write.
    fn restores(&self) -> Result<Vec<Restore>, JournalError> {
        self.check_journal()?;
        let data = self.read_document()?;
        let Some(Value::Array(rows)) = data.get("entries") else {
            return Err(value_error(format!("invalid {} journal", self.label)));
        };
        let mut seen = Vec::new();
        rows.iter()
            .map(|row| self.restore_of(row, &mut seen))
            .collect()
    }

    /// Whether the journal holds text Python alone words, found by reading it as `rollback` does, with no write.
    #[must_use]
    pub fn is_only_python(&self) -> bool {
        matches!(self.restores(), Err(JournalError::OnlyPython))
    }

    /// `rollback`: put every file back to its original, refusing (before any write) when one differs from both
    /// its original and its replacement. Running it again after an interruption finishes the restore.
    ///
    /// # Errors
    /// `ValueError`/`TypeError` for a malformed journal, `DivergedError` naming the changed files, the symlink
    /// refusal and any `OSError`; [`JournalError::OnlyPython`] for a journal text Python alone words.
    pub fn rollback(&self) -> Result<(), JournalError> {
        let restore = self.restores()?;
        let diverged: Vec<&str> = restore
            .iter()
            .filter(|item| item.diverged)
            .map(|item| item.relative.as_str())
            .collect();
        if !diverged.is_empty() {
            return Err(py_error(
                "DivergedError",
                format!(
                    "{} refused changed files: {}",
                    self.label,
                    diverged.join(", ")
                ),
            ));
        }
        for item in restore.iter().filter(|item| item.current != item.original) {
            self.restore(item)?;
        }
        Ok(())
    }

    fn restore(&self, item: &Restore) -> Result<(), PyError> {
        let target = &item.target;
        safe_io::refuse_symlink_chain(&self.root, target).map_err(|e| unsafe_path(e, target))?;
        match &item.original {
            None => std::fs::remove_file(target).map_err(|error| os_error(target, &error)),
            Some(original) => safe_io::replace_file(target, original, None)
                .map_err(|error| replace_error(target, &error)),
        }
    }

    /// `clear`: delete the journal once the operation is done or rolled back. Like Python it does not sync the
    /// folder afterwards, so a power loss can bring the journal back (a rollback then finds nothing to restore).
    ///
    /// # Errors
    /// The symlink refusal, `FileNotFoundError` without a journal.
    pub fn clear(&self) -> Result<(), PyError> {
        self.check_journal()?;
        std::fs::remove_file(&self.journal).map_err(|error| os_error(&self.journal, &error))
    }
}

/// `jobs.take_run_lock`: the run lock of `folder` (made private), `None` while another holder has it.
///
/// # Errors
/// The `OSError` of the folder, the lock file or the lock.
pub fn take_run_lock(folder: &Path) -> Result<Option<std::fs::File>, PyError> {
    files::private_dir(folder).map_err(|error| os_error(folder, &error))?;
    let path = folder.join(LOCK_NAME);
    let lock = locks::open_lock(&path, 0o600).map_err(|error| os_error(&path, &error))?;
    match locks::try_lock(&lock, false) {
        Ok(()) => Ok(Some(lock)),
        Err(error) if error.kind() == ErrorKind::WouldBlock => {
            locks::release(lock);
            Ok(None)
        }
        Err(error) => {
            locks::release(lock);
            Err(os_error(&path, &error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const GOOD_DIGEST: &str = "11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437";
    const SPLIT: &str = ".split-recovery";

    fn change(path: &Path, original: Option<&[u8]>, after: Option<&[u8]>) -> Change {
        Change {
            path: path.to_path_buf(),
            original: original.map(<[u8]>::to_vec),
            after: after.map(<[u8]>::to_vec),
        }
    }

    fn split(dir: &Path) -> FileJournal {
        FileJournal::new(dir, SPLIT, 2).unwrap()
    }

    /// A journal text left by a crash, in the folder of `directory`.
    fn plant(dir: &Path, directory: &str, text: &str) {
        fs::create_dir(dir.join(directory)).unwrap();
        fs::write(dir.join(directory).join("journal.json"), text).unwrap();
    }

    fn tree(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let mut found = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(folder) = stack.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    found.push((path.clone(), None));
                    stack.push(path);
                } else {
                    found.push((path.clone(), fs::read(&path).ok()));
                }
            }
        }
        found.sort();
        found
    }

    fn py(error: JournalError) -> (&'static str, String) {
        match error {
            JournalError::Py(error) => (error.name, error.message),
            JournalError::OnlyPython => ("OnlyPython", String::new()),
        }
    }

    fn entry_text(original: &str, after: &str) -> String {
        format!(
            r#"{{"version": 2, "entries": [{{"path": "note", "original": "{original}", "after": "{after}"}}]}}"#
        )
    }

    #[test]
    fn create_delete_empty_and_retry_after_an_interrupted_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let journal = split(root);
        let (new, deleted, empty) = (root.join("new"), root.join("deleted"), root.join("empty"));
        fs::write(&deleted, "old").unwrap();
        fs::write(&empty, "").unwrap();
        journal
            .locked(|| {
                journal
                    .publish(&[
                        change(&new, None, Some(b"")),
                        change(&deleted, Some(b"old"), None),
                        change(&empty, Some(b""), Some(b"changed")),
                    ])
                    .unwrap();
                let text = fs::read_to_string(journal.journal_path()).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&text).unwrap()["version"],
                    SPLIT_VERSION
                );
                fs::write(&new, "").unwrap();
                fs::remove_file(&deleted).unwrap();
                fs::write(&empty, "changed").unwrap();
                // An interruption after the first restore: the rerun finishes, and a rerun after that is a no-op.
                fs::remove_file(&new).unwrap();
                journal.rollback().unwrap();
                journal.rollback().unwrap();
                assert!(!new.exists());
                assert_eq!(fs::read(&deleted).unwrap(), b"old");
                assert_eq!(fs::read(&empty).unwrap(), b"");
                journal.clear().unwrap();
                assert!(!journal.pending().unwrap());
            })
            .unwrap();
    }

    #[test]
    fn publish_checks_the_originals_and_rollback_refuses_divergence() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (a, b) = (root.join("a"), root.join("b"));
        fs::write(&a, "old").unwrap();
        fs::write(&b, "").unwrap();
        let journal = split(root);
        journal.locked(|| ()).unwrap(); // makes the private folder
        let wrong = journal.publish(&[change(&a, Some(b"wrong"), Some(b"new"))]);
        assert_eq!(
            wrong,
            Err(PyError::value("file changed before journal publication: a"))
        );
        assert!(!journal.pending().unwrap());
        journal
            .publish(&[
                change(&a, Some(b"old"), Some(b"new")),
                change(&b, Some(b""), None),
            ])
            .unwrap();
        let again = journal.publish(&[]);
        assert_eq!(
            again,
            Err(PyError::new(
                "FileExistsError",
                "an file recovery journal already exists"
            ))
        );
        fs::write(&a, "new").unwrap();
        fs::write(&b, "edited").unwrap();
        let (name, message) = py(journal.rollback().unwrap_err());
        assert_eq!(name, "DivergedError");
        assert_eq!(message, "file recovery refused changed files: b");
        assert_eq!(fs::read(&a).unwrap(), b"new");
    }

    #[test]
    fn publish_rejects_unsafe_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let journal = split(root);
        let escape = root.join("..").join("escape");
        let inside = root.join(SPLIT).join("x");
        let relative = PathBuf::from("note");
        for (path, name, message) in [
            (
                root.to_path_buf(),
                "ValueError",
                "invalid file path".to_owned(),
            ),
            (escape, "ValueError", "invalid file path".to_owned()),
            (inside, "ValueError", "invalid file path".to_owned()),
            (
                relative,
                "ValueError",
                "file path must be absolute".to_owned(),
            ),
        ] {
            let error = journal
                .publish(&[change(&path, None, Some(b"x"))])
                .unwrap_err();
            assert_eq!((error.name, error.message), (name, message), "{path:?}");
        }
        // An absolute path outside the root (`/elsewhere/x` is not absolute on Windows): another temporary folder.
        let elsewhere = tempfile::tempdir().unwrap();
        let away = elsewhere.path().join("x");
        let quoted = super::quoted;
        let outside = journal
            .publish(&[change(&away, None, Some(b"x"))])
            .unwrap_err();
        assert_eq!(
            outside.message,
            format!(
                "{} is not in the subpath of {}",
                quoted(&away),
                quoted(root)
            )
        );
        let import = FileJournal::new(root, ".import-recovery", 1).unwrap();
        let no_after = import.publish(&[change(&root.join("n"), None, None)]);
        assert_eq!(
            no_after,
            Err(PyError::value("invalid import recovery digest"))
        );
        let inside = FileJournal::new(root, ".import-recovery", 1)
            .unwrap()
            .publish(&[change(&root.join(".import-recovery/x"), None, Some(b""))]);
        assert_eq!(inside, Err(PyError::value("invalid import path")));
    }

    #[test]
    fn publish_refuses_a_path_named_twice_before_any_write() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = root.join("a");
        fs::write(&a, "old").unwrap();
        let journal = split(root);
        journal.locked(|| ()).unwrap();
        let before = tree(root);
        let error = journal
            .publish(&[
                change(&a, Some(b"old"), Some(b"x")),
                change(&root.join(".").join("a"), Some(b"old"), Some(b"y")),
            ])
            .unwrap_err();
        assert_eq!(error.name, "ValueError");
        assert!(error.message.contains("twice"), "{}", error.message);
        assert_eq!(tree(root), before);
    }

    #[cfg(unix)]
    #[test]
    fn publish_refuses_a_name_that_is_not_utf8_before_any_write() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let odd = root.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        // macOS (APFS) refuses a name that is not UTF-8 (`EILSEQ`): nothing to test there.
        if fs::write(&odd, "old").is_err() {
            return;
        }
        let journal = split(root);
        journal.locked(|| ()).unwrap();
        let before = tree(root);
        let error = journal
            .publish(&[change(&odd, Some(b"old"), Some(b"x"))])
            .unwrap_err();
        assert_eq!(error.name, "ValueError");
        assert!(error.message.contains("UTF-8"), "{}", error.message);
        assert_eq!(tree(root), before);
    }

    /// Python injects an `OSError` into the second `replace_file` of a rollback: the journal stays, the files
    /// before the failure are restored, and a rerun finishes.
    #[cfg(unix)]
    #[test]
    fn a_restore_that_fails_midway_keeps_the_journal_and_a_rerun_finishes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (first, locked, last) = (
            root.join("first"),
            root.join("ro/locked"),
            root.join("last"),
        );
        fs::create_dir(root.join("ro")).unwrap();
        for path in [&first, &locked, &last] {
            fs::write(path, "old").unwrap();
        }
        let journal = split(root);
        journal
            .locked(|| {
                journal
                    .publish(&[
                        change(&first, Some(b"old"), Some(b"new")),
                        change(&locked, Some(b"old"), Some(b"new")),
                        change(&last, Some(b"old"), Some(b"new")),
                    ])
                    .unwrap();
                for path in [&first, &locked, &last] {
                    fs::write(path, "new").unwrap();
                }
                let readonly = |mode| {
                    fs::set_permissions(root.join("ro"), fs::Permissions::from_mode(mode)).unwrap();
                };
                readonly(0o500);
                let error = journal.rollback();
                readonly(0o700);
                let (name, message) = py(error.unwrap_err());
                assert_eq!(name, "PermissionError");
                assert!(message.contains("Permission denied"), "{message}");
                assert!(journal.pending().unwrap());
                assert_eq!(fs::read(&first).unwrap(), b"old");
                assert_eq!(fs::read(&locked).unwrap(), b"new");
                assert_eq!(fs::read(&last).unwrap(), b"new");
                journal.rollback().unwrap();
                assert_eq!(fs::read(&locked).unwrap(), b"old");
                assert_eq!(fs::read(&last).unwrap(), b"old");
                journal.clear().unwrap();
            })
            .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_path_or_journal_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let journal = split(root);
        std::os::unix::fs::symlink(root.join("elsewhere"), root.join("link")).unwrap();
        let error = journal
            .publish(&[change(&root.join("link").join("x"), None, Some(b"x"))])
            .unwrap_err();
        assert_eq!(error.name, "UnsafePathError");
        assert!(
            error.message.ends_with("link is a symlink"),
            "{}",
            error.message
        );

        fs::create_dir(root.join(SPLIT)).unwrap();
        std::os::unix::fs::symlink(
            root.join("elsewhere"),
            root.join(SPLIT).join("journal.json"),
        )
        .unwrap();
        assert_eq!(journal.pending().unwrap_err().name, "UnsafePathError");
        assert_eq!(journal.clear().unwrap_err().name, "UnsafePathError");
        assert_eq!(py(journal.rollback().unwrap_err()).0, "UnsafePathError");
        assert_eq!(journal.locked(|| ()).unwrap_err().name, "UnsafePathError");
    }

    #[test]
    fn reads_an_existing_version_one_journal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("note"), "new").unwrap();
        plant(
            root,
            ".import-recovery",
            &format!(
                r#"{{"version": 1, "entries": [{{"path": "note", "original": "b2xk", "after": "{GOOD_DIGEST}"}}]}}"#
            ),
        );
        let journal = FileJournal::new(root, ".import-recovery", 1).unwrap();
        journal.locked(|| journal.rollback().unwrap()).unwrap();
        assert_eq!(fs::read(root.join("note")).unwrap(), b"old");
    }

    #[test]
    fn a_float_or_boolean_version_equal_to_the_number_is_read_as_python_does() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        plant(root, SPLIT, r#"{"version": 2.0, "entries": []}"#);
        split(root).rollback().unwrap();
        plant(
            root,
            ".import-recovery",
            r#"{"version": true, "entries": []}"#,
        );
        FileJournal::new(root, ".import-recovery", 1)
            .unwrap()
            .rollback()
            .unwrap();
    }

    #[test]
    fn rollback_rejects_a_malformed_v2_before_restoring() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let target = root.join("note");
        fs::write(&target, "new").unwrap();
        let journal = split(root);
        for second in [
            r#"{"path": "note2", "after": null}"#,
            r#"{"path": "./note", "original": null, "after": "11507a0e2f5e69d5dfa40a62a1bd7b6ee57e6bcd85c67c9b8431b36fff21c437"}"#,
        ] {
            let text = format!(
                r#"{{"version": 2, "entries": [{{"path": "note", "original": "b2xk", "after": "{GOOD_DIGEST}"}}, {second}]}}"#
            );
            let _ = fs::remove_dir_all(root.join(SPLIT));
            plant(root, SPLIT, &text);
            let error = journal.rollback().unwrap_err();
            assert_eq!(
                py(error),
                ("ValueError", "invalid file recovery entry".to_owned())
            );
            assert_eq!(fs::read(&target).unwrap(), b"new");
            assert!(journal.pending().unwrap());
        }
    }

    #[test]
    fn rollback_rejects_an_invalid_journal_and_leaves_the_tree() {
        let wrong_digest = entry_text("b2xk", &GOOD_DIGEST[..63]);
        let cases: [(&str, &str, &str, &str); 9] = [
            (
                "[]",
                "ValueError",
                "invalid file recovery journal",
                "json_list",
            ),
            (
                r#"{"version": 1, "entries": []}"#,
                "ValueError",
                "invalid file recovery journal",
                "wrong_version",
            ),
            (
                r#"{"version": 2, "entries": {}}"#,
                "ValueError",
                "invalid file recovery journal",
                "entries_not_list",
            ),
            (
                r#"{"version": 2, "entries": [{}]}"#,
                "TypeError",
                "invalid file recovery entry",
                "entry_without_path",
            ),
            (
                r#"{"version": 2, "entries": ["note"]}"#,
                "TypeError",
                "invalid file recovery entry",
                "entry_not_dict",
            ),
            (
                &wrong_digest,
                "ValueError",
                "invalid file recovery digest",
                "after_63_hex",
            ),
            (
                r#"{"version": 2, "entries": [{"path": "note", "original": "b2xk"}]}"#,
                "ValueError",
                "invalid file recovery digest",
                "after_missing",
            ),
            (
                r#"{"version": 2, "entries": [{"path": "note", "original": 5, "after": null}]}"#,
                "TypeError",
                "argument should be a bytes-like object or ASCII string, not 'int'",
                "original_not_text",
            ),
            (
                r#"{"version": 2, "entries": [{"path": "note", "original": "é", "after": null}]}"#,
                "ValueError",
                "string argument should contain only ASCII characters",
                "original_not_ascii",
            ),
        ];
        for (text, name, message, case) in cases {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("note"), "new").unwrap();
            plant(dir.path(), SPLIT, text);
            let before = tree(dir.path());
            let error = split(dir.path()).rollback().unwrap_err();
            assert_eq!(py(error), (name, message.to_owned()), "{case}");
            assert_eq!(tree(dir.path()), before, "{case}");
        }
    }

    #[test]
    fn a_journal_python_words_and_this_port_cannot_is_left_to_python() {
        let bad_original = entry_text("!!", GOOD_DIGEST);
        let not_json = "{".to_owned();
        let huge = r#"{"version": 2, "entries": [], "x": 1e999}"#.to_owned();
        for text in [bad_original, not_json, huge] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("note"), "new").unwrap();
            plant(dir.path(), SPLIT, &text);
            let before = tree(dir.path());
            assert_eq!(
                split(dir.path()).rollback(),
                Err(JournalError::OnlyPython),
                "{text}"
            );
            assert_eq!(tree(dir.path()), before);
        }
        let dir = tempfile::tempdir().unwrap();
        plant(dir.path(), SPLIT, "");
        fs::write(dir.path().join(SPLIT).join("journal.json"), [0xff, 0xfe]).unwrap();
        assert_eq!(split(dir.path()).rollback(), Err(JournalError::OnlyPython));
    }

    #[test]
    fn rollback_without_a_journal_is_file_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let error = split(dir.path()).rollback().unwrap_err();
        let (name, message) = py(error);
        assert_eq!(name, "FileNotFoundError");
        assert!(message.starts_with("[Errno 2] "), "{message}");
    }

    #[test]
    fn rollback_rejects_a_version_one_entry_without_a_digest() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("note"), "new").unwrap();
        plant(
            dir.path(),
            ".import-recovery",
            r#"{"version": 1, "entries": [{"path": "note", "original": "b2xk", "after": null}]}"#,
        );
        let before = tree(dir.path());
        let error = FileJournal::new(dir.path(), ".import-recovery", 1)
            .unwrap()
            .rollback()
            .unwrap_err();
        assert_eq!(
            py(error),
            ("ValueError", "invalid import recovery digest".to_owned())
        );
        assert_eq!(tree(dir.path()), before);
    }

    #[test]
    fn a_row_path_outside_the_root_or_with_dots_is_refused_like_a_publish_path() {
        let dir = tempfile::tempdir().unwrap();
        for (path, message) in [
            ("../x", "invalid file path"),
            ("", "invalid file path"),
            (".split-recovery/x", "invalid file path"),
        ] {
            let text = format!(
                r#"{{"version": 2, "entries": [{{"path": "{path}", "original": null, "after": null}}]}}"#
            );
            let _ = fs::remove_dir_all(dir.path().join(SPLIT));
            plant(dir.path(), SPLIT, &text);
            let error = split(dir.path()).rollback().unwrap_err();
            assert_eq!(py(error), ("ValueError", message.to_owned()), "{path}");
        }
    }

    #[test]
    fn a_second_holder_of_the_run_lock_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let journal = split(dir.path());
        let second = split(dir.path());
        journal
            .locked(|| {
                let error = second.locked(|| ()).unwrap_err();
                assert_eq!(
                    error,
                    PyError::new(
                        "BlockingIOError",
                        "another file operation or recovery is running"
                    )
                );
            })
            .unwrap();
        second.locked(|| ()).unwrap(); // released
        let import = FileJournal::new(dir.path(), ".import-recovery", 1).unwrap();
        let other = FileJournal::new(dir.path(), ".import-recovery", 1).unwrap();
        import
            .locked(|| {
                assert_eq!(
                    other.locked(|| ()).unwrap_err().message,
                    "another import or recovery is running"
                );
            })
            .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_locked_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        split(dir.path()).locked(|| ()).unwrap();
        let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(dir.path().join(SPLIT)), 0o700);
        assert_eq!(mode(dir.path().join(SPLIT).join(LOCK_NAME)), 0o600);
    }

    #[test]
    fn the_constructor_rejects_invalid_arguments() {
        let absolute = std::env::temp_dir();
        let dotted = absolute.join("a").join("..").join("b");
        for (root, directory, version, message) in [
            (
                PathBuf::from("relative"),
                SPLIT,
                2,
                "journal root must be absolute and contained",
            ),
            (
                dotted,
                SPLIT,
                2,
                "journal root must be absolute and contained",
            ),
            (absolute.clone(), "a/b", 2, "invalid journal directory"),
            (absolute.clone(), "", 2, "invalid journal directory"),
            (absolute.clone(), "..", 2, "invalid journal directory"),
            (absolute.clone(), ".", 2, "invalid journal directory"),
            (absolute.clone(), "a/", 2, "invalid journal directory"),
            (absolute.clone(), SPLIT, 3, "invalid journal version"),
        ] {
            let error = FileJournal::new(&root, directory, version).unwrap_err();
            assert_eq!(error, PyError::value(message), "{root:?} {directory:?}");
        }
    }

    /// The file Python's `FileJournal` reads: same keys and JSON types, `original` as padded standard base64 and
    /// `after` as the lowercase SHA-256, `null` for an absent original or a deleted file.
    #[test]
    fn the_journal_written_has_the_shape_python_reads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (kept, created, deleted) = (
            root.join("kept"),
            root.join("sub/created"),
            root.join("gone"),
        );
        fs::write(&kept, b"\xff\xfe binary ~~?").unwrap();
        fs::write(&deleted, b"x").unwrap();
        fs::create_dir(root.join("sub")).unwrap();
        let journal = split(root);
        journal
            .locked(|| {
                journal
                    .publish(&[
                        change(&kept, Some(b"\xff\xfe binary ~~?"), Some(b"abc")),
                        change(&created, None, Some(b"")),
                        change(&deleted, Some(b"x"), None),
                    ])
                    .unwrap();
            })
            .unwrap();
        let data: Value =
            serde_json::from_slice(&fs::read(journal.journal_path()).unwrap()).unwrap();
        assert_eq!(data["version"], 2);
        let rows = data["entries"].as_array().unwrap();
        assert_eq!(rows[0]["path"], "kept");
        assert_eq!(rows[0]["original"], "//4gYmluYXJ5IH5+Pw==");
        assert_eq!(
            rows[0]["after"],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(rows[1]["path"], "sub/created");
        assert_eq!(rows[1]["original"], Value::Null);
        assert_eq!(rows[2]["after"], Value::Null);
        for row in rows {
            assert_eq!(row.as_object().unwrap().len(), 3);
        }
        // The same reader recovers from it.
        fs::write(&kept, b"abc").unwrap();
        fs::write(&created, b"").unwrap();
        fs::remove_file(&deleted).unwrap();
        journal.rollback().unwrap();
        assert_eq!(fs::read(&kept).unwrap(), b"\xff\xfe binary ~~?");
        assert!(!created.exists());
        assert_eq!(fs::read(&deleted).unwrap(), b"x");
    }

    #[test]
    fn publish_without_the_private_folder_fails_as_a_python_replace_does() {
        let dir = tempfile::tempdir().unwrap();
        let error = split(dir.path()).publish(&[]).unwrap_err();
        assert_eq!(error.name, "FileNotFoundError");
        assert!(
            error
                .message
                .starts_with("[Errno 2] No such file or directory: '")
        );
    }

    #[test]
    fn python_base64_accepts_non_zero_trailing_bits() {
        assert_eq!(decode("YR==").unwrap(), b"a");
        assert!(decode("YQ=").is_err());
        assert!(decode("YQ==\n").is_err());
    }
}
