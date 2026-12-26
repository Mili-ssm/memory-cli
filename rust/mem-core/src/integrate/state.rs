//! What `mem-integrate` remembers between and within runs (`state.py`): the done list and the record of each run.
//!
//! Both live in a state folder: `done.json` (`{note handle: digest}`) and `<run id>/record.json`. A missing file reads
//! as empty. One that cannot be read, is no JSON or holds a value this port does not is [`Unmodeled`]: the caller
//! refuses, it never rewrites a file it half read.

use crate::files::io_error;
use crate::platform::safe_io;
use crate::platform::state_file::{self, StateFile};
use crate::py::PyError;
use crate::py::json::Mode;
use crate::py::json::dump::{Layout, dumps_with};
use crate::py::json::value::{PyValue, parse_value_state};
use std::path::Path;

pub const DONE_FILE: &str = "done.json";
pub const RECORD_FILE: &str = "record.json";
pub const INTENT_FILE: &str = "intent.json";
const STATE_MODE: u32 = 0o600;

/// The file is there and cannot be used: why, with its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmodeled(pub String);

/// A file's JSON; `Ok(None)` when it is missing.
fn read_json(path: &Path) -> Result<Option<PyValue>, Unmodeled> {
    match state_file::read(path, parse_value_state) {
        StateFile::Missing => Ok(None),
        StateFile::Value(value) => Ok(Some(value)),
        StateFile::Unusable(why) => Err(Unmodeled(state_file::refusal(path.display(), &why))),
    }
}

fn write_json(path: &Path, value: &PyValue) -> Result<(), PyError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| io_error(parent, &error))?;
    }
    let text = dumps_with(value, Mode::Ascii, Layout::indented(2));
    safe_io::replace_file(path, text.as_bytes(), Some(STATE_MODE))
        .map_err(|error| io_error(path, &error))
}

/// The done list: note handle to digest, in the order the file holds them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Done(Vec<(String, PyValue)>);

impl Done {
    /// `is_done`: the note was handled at exactly this digest.
    #[must_use]
    pub fn is_done(&self, handle: &str, digest: &str) -> bool {
        self.0
            .iter()
            .any(|(key, value)| key == handle && *value == PyValue::Str(digest.to_owned()))
    }

    fn set(&mut self, handle: &str, digest: &str) {
        let value = PyValue::Str(digest.to_owned());
        match self.0.iter_mut().find(|(key, _)| key == handle) {
            Some(slot) => slot.1 = value,
            None => self.0.push((handle.to_owned(), value)),
        }
    }

    /// The number of notes held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// `read_done`: entries that are not text to text are dropped.
///
/// # Errors
/// [`Unmodeled`] for a file that cannot be used.
pub fn read_done(folder: &Path) -> Result<Done, Unmodeled> {
    Ok(match read_json(&folder.join(DONE_FILE))? {
        Some(PyValue::Dict(pairs)) => Done(
            pairs
                .into_iter()
                .filter(|(_, value)| matches!(value, PyValue::Str(_) | PyValue::LoneStr(_)))
                .collect(),
        ),
        _ => Done::default(),
    })
}

/// `mark_done`: the note is handled at this digest.
///
/// # Errors
/// A `ValueError` for a list this port cannot hold (nothing is written), or the write's `OSError`.
pub fn mark_done(folder: &Path, handle: &str, digest: &str) -> Result<(), PyError> {
    let mut done = read_done(folder).map_err(|Unmodeled(why)| PyError::value(why))?;
    done.set(handle, digest);
    write_json(&folder.join(DONE_FILE), &PyValue::Dict(done.0))
}

/// One group a command wrote: the files it changed (`s:<handle>` for a synthesis).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRecord {
    pub handles: Vec<String>,
    pub group_id: String,
    /// `integrate` today.
    pub kind: String,
    pub undone: bool,
}

/// One run's record.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRecord {
    pub run_id: String,
    pub started: String,
    pub groups: Vec<GroupRecord>,
    /// A JSON number as the file holds it (an int stays an int when the record is rewritten).
    pub cost: PyValue,
    pub failures: Vec<String>,
}

impl RunRecord {
    /// A record at the start of a run.
    #[must_use]
    pub fn new(run_id: &str, started: &str) -> Self {
        Self {
            run_id: run_id.to_owned(),
            started: started.to_owned(),
            groups: Vec::new(),
            cost: PyValue::Float(0.0),
            failures: Vec::new(),
        }
    }

    /// The cost as a number (the record holds only numbers there).
    #[must_use]
    pub fn cost_usd(&self) -> f64 {
        match &self.cost {
            #[expect(clippy::cast_precision_loss, reason = "a cost in USD")]
            PyValue::Int(n) => *n as f64,
            PyValue::Float(f) => *f,
            _ => 0.0,
        }
    }

    fn to_value(&self) -> PyValue {
        let strings =
            |items: &[String]| PyValue::List(items.iter().cloned().map(PyValue::Str).collect());
        let groups = self
            .groups
            .iter()
            .map(|g| {
                PyValue::Dict(vec![
                    ("handles".to_owned(), strings(&g.handles)),
                    ("group_id".to_owned(), PyValue::Str(g.group_id.clone())),
                    ("kind".to_owned(), PyValue::Str(g.kind.clone())),
                    ("undone".to_owned(), PyValue::Bool(g.undone)),
                ])
            })
            .collect();
        PyValue::Dict(vec![
            ("run_id".to_owned(), PyValue::Str(self.run_id.clone())),
            ("started".to_owned(), PyValue::Str(self.started.clone())),
            ("groups".to_owned(), PyValue::List(groups)),
            ("cost".to_owned(), self.cost.clone()),
            ("failures".to_owned(), strings(&self.failures)),
        ])
    }
}

/// `write_record`: rewrite the run's record (`<run id>/record.json`).
///
/// # Errors
/// The write's `OSError`.
pub fn write_record(folder: &Path, record: &RunRecord) -> Result<(), PyError> {
    write_json(
        &folder.join(&record.run_id).join(RECORD_FILE),
        &record.to_value(),
    )
}

/// What reading a record found.
#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    /// `None` in Python: no file, not an object, or a field Python's constructor refuses.
    Missing,
    Record(RunRecord),
    /// Python reads it and then fails or misbehaves on a value of the wrong type (a traceback): never guessed at.
    Odd(String),
}

fn text_field(data: &PyValue, key: &str) -> Result<Option<String>, String> {
    match data.get(key) {
        None => Ok(None),
        Some(PyValue::Str(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("`{key}` is not text")),
    }
}

fn texts(value: &PyValue, what: &str) -> Result<Vec<String>, String> {
    match value {
        PyValue::List(items) => items
            .iter()
            .map(|item| match item {
                PyValue::Str(text) => Ok(text.clone()),
                _ => Err(format!("{what} holds a value that is not text")),
            })
            .collect(),
        _ => Err(format!("{what} is not a list")),
    }
}

fn group_of(data: &PyValue) -> Result<Option<GroupRecord>, String> {
    let PyValue::Dict(_) = data else {
        return Ok(None);
    };
    let (Some(handles), Some(group_id), Some(kind)) =
        (data.get("handles"), data.get("group_id"), data.get("kind"))
    else {
        return Ok(None);
    };
    let (PyValue::Str(group_id), PyValue::Str(kind)) = (group_id, kind) else {
        return Err("a group whose id or kind is not text".to_owned());
    };
    let undone = match data.get("undone") {
        None => false,
        Some(PyValue::Bool(flag)) => *flag,
        Some(_) => return Err("a group whose `undone` is not true or false".to_owned()),
    };
    Ok(Some(GroupRecord {
        handles: texts(handles, "the handles of a group")?,
        group_id: group_id.clone(),
        kind: kind.clone(),
        undone,
    }))
}

fn record_of(data: &PyValue) -> Result<Option<RunRecord>, String> {
    let PyValue::Dict(_) = data else {
        return Ok(None);
    };
    let (Some(run_id), Some(started)) = (text_field(data, "run_id")?, text_field(data, "started")?)
    else {
        return Ok(None);
    };
    let groups = match data.get("groups") {
        None => Vec::new(),
        Some(PyValue::List(items)) => {
            let mut groups = Vec::new();
            for item in items {
                match group_of(item)? {
                    Some(group) => groups.push(group),
                    None => return Ok(None),
                }
            }
            groups
        }
        Some(_) => return Ok(None),
    };
    let cost = match data.get("cost") {
        None => PyValue::Float(0.0),
        Some(number @ (PyValue::Int(_) | PyValue::Float(_))) => number.clone(),
        Some(_) => return Err("`cost` is not a number".to_owned()),
    };
    let failures = match data.get("failures") {
        None => Vec::new(),
        Some(other) => texts(other, "`failures`")?,
    };
    Ok(Some(RunRecord {
        run_id,
        started,
        groups,
        cost,
        failures,
    }))
}

/// `read_record` of `<folder>/<run_id>/record.json`.
///
/// # Errors
/// [`Unmodeled`] for a file that cannot be used.
pub fn read_record(folder: &Path, run_id: &str) -> Result<Read, Unmodeled> {
    let Some(data) = read_json(&folder.join(run_id).join(RECORD_FILE))? else {
        return Ok(Read::Missing);
    };
    Ok(match record_of(&data) {
        Ok(Some(record)) => Read::Record(record),
        Ok(None) => Read::Missing,
        Err(why) => Read::Odd(why),
    })
}

/// `last_run_id`: the newest run in the state folder that has a record (run ids start with their start time).
#[must_use]
pub fn last_run_id(folder: &Path) -> Option<String> {
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|entry| entry.path().join(RECORD_FILE).is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .max()
}

/// An apply about to run: its reserved group, the synthesis, the notes (handle, digest) and the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub group: String,
    pub synthesis: String,
    pub notes: Vec<(String, String)>,
    pub run_id: String,
}

/// The intent file exists but is not a valid intent (or one cannot be written over).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentError(pub String);

/// `write_intent`: an existing intent is never overwritten: it is the only record of its apply.
///
/// # Errors
/// [`IntentError`] when one exists; `Err(Err)` is the write's `OSError`.
pub fn write_intent(folder: &Path, intent: &Intent) -> Result<(), Result<IntentError, PyError>> {
    if folder.join(INTENT_FILE).exists() {
        return Err(Ok(IntentError(
            "an unresolved intent file exists".to_owned(),
        )));
    }
    let strings = |pairs: &[(String, String)]| {
        PyValue::List(
            pairs
                .iter()
                .map(|(handle, digest)| {
                    PyValue::Dict(vec![
                        ("handle".to_owned(), PyValue::Str(handle.clone())),
                        ("digest".to_owned(), PyValue::Str(digest.clone())),
                    ])
                })
                .collect(),
        )
    };
    let value = PyValue::Dict(vec![
        ("group".to_owned(), PyValue::Str(intent.group.clone())),
        (
            "synthesis".to_owned(),
            PyValue::Str(intent.synthesis.clone()),
        ),
        ("notes".to_owned(), strings(&intent.notes)),
        ("run_id".to_owned(), PyValue::Str(intent.run_id.clone())),
    ]);
    write_json(&folder.join(INTENT_FILE), &value).map_err(Err)
}

fn text_of(value: Option<&PyValue>) -> Option<String> {
    match value {
        Some(PyValue::Str(text)) => Some(text.clone()),
        _ => None,
    }
}

fn intent_of(data: &PyValue) -> Option<Intent> {
    let PyValue::List(items) = data.get("notes")? else {
        return None;
    };
    let notes = items
        .iter()
        .map(|note| Some((text_of(note.get("handle"))?, text_of(note.get("digest"))?)))
        .collect::<Option<_>>()?;
    Some(Intent {
        group: text_of(data.get("group"))?,
        synthesis: text_of(data.get("synthesis"))?,
        notes,
        run_id: text_of(data.get("run_id"))?,
    })
}

/// `read_intent`: the pending intent; `None` when there is none.
///
/// # Errors
/// [`IntentError`] when the file is not a valid intent (unreadable, no JSON, the wrong shape, or a value this port does
/// not hold): the intent is kept, nothing is guessed.
pub fn read_intent(folder: &Path) -> Result<Option<Intent>, IntentError> {
    let path = folder.join(INTENT_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(IntentError(error.to_string())),
    };
    let text = String::from_utf8(bytes).map_err(|error| IntentError(error.to_string()))?;
    match parse_value_state(&text) {
        Err(why) => Err(IntentError(why.0.to_owned())),
        Ok(None) => Err(IntentError("not JSON".to_owned())),
        Ok(Some(data)) => intent_of(&data)
            .map(Some)
            .ok_or_else(|| IntentError("unexpected shape".to_owned())),
    }
}

/// `delete_intent` (`unlink(missing_ok=True)`).
///
/// # Errors
/// The `OSError` for anything but a missing file: the intent stays, and the caller must not go on.
pub fn delete_intent(folder: &Path) -> Result<(), PyError> {
    let path = folder.join(INTENT_FILE);
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(io_error(&path, &error)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> tempfile::TempDir {
        tempfile::tempdir().expect("temp")
    }

    #[cfg(unix)] // Windows says that such a path is not found
    #[test]
    fn an_intent_that_cannot_be_read_is_not_a_missing_one() {
        let dir = folder();
        assert_eq!(read_intent(dir.path()), Ok(None));
        let blocked = dir.path().join("file");
        std::fs::write(&blocked, "").unwrap();
        assert!(read_intent(&blocked).is_err());
    }

    #[test]
    fn the_done_list_keeps_its_order_and_writes_indent_2_without_a_final_newline() {
        let dir = folder();
        mark_done(dir.path(), "b", "d1").unwrap();
        mark_done(dir.path(), "a", "d2").unwrap();
        mark_done(dir.path(), "b", "d3").unwrap();
        let text = std::fs::read_to_string(dir.path().join(DONE_FILE)).unwrap();
        assert_eq!(text, "{\n  \"b\": \"d3\",\n  \"a\": \"d2\"\n}");
        let done = read_done(dir.path()).unwrap();
        assert!(done.is_done("b", "d3") && !done.is_done("b", "d1") && done.len() == 2);
    }

    #[test]
    fn the_files_equal_the_bytes_python_writes() {
        let dir = folder();
        let mut record = RunRecord::new("r1", "2026-12-01T10:00:00+0000");
        record.groups.push(GroupRecord {
            handles: vec!["s:x".to_owned()],
            group_id: "g1".to_owned(),
            kind: "integrate".to_owned(),
            undone: true,
        });
        record.cost = PyValue::Float(0.25);
        record.failures.push("\u{e9} failed".to_owned());
        write_record(dir.path(), &record).unwrap();
        let text = |path: &str| std::fs::read_to_string(dir.path().join(path)).unwrap();
        assert_eq!(
            text("r1/record.json"),
            "{\n  \"run_id\": \"r1\",\n  \"started\": \"2026-12-01T10:00:00+0000\",\n  \"groups\": [\n    {\n      \"handles\": [\n        \"s:x\"\n      ],\n      \"group_id\": \"g1\",\n      \"kind\": \"integrate\",\n      \"undone\": true\n    }\n  ],\n  \"cost\": 0.25,\n  \"failures\": [\n    \"\\u00e9 failed\"\n  ]\n}"
        );
        write_record(dir.path(), &RunRecord::new("r2", "s")).unwrap();
        assert_eq!(
            text("r2/record.json"),
            "{\n  \"run_id\": \"r2\",\n  \"started\": \"s\",\n  \"groups\": [],\n  \"cost\": 0.0,\n  \"failures\": []\n}"
        );
        let intent = Intent {
            group: "g".into(),
            synthesis: "syn".into(),
            notes: vec![("n".into(), "d".into())],
            run_id: "r1".into(),
        };
        write_intent(dir.path(), &intent).unwrap();
        assert_eq!(
            text("intent.json"),
            "{\n  \"group\": \"g\",\n  \"synthesis\": \"syn\",\n  \"notes\": [\n    {\n      \"handle\": \"n\",\n      \"digest\": \"d\"\n    }\n  ],\n  \"run_id\": \"r1\"\n}"
        );
    }

    #[test]
    fn a_done_list_or_record_that_cannot_be_read_is_refused() {
        let dir = folder();
        std::fs::create_dir(dir.path().join(DONE_FILE)).unwrap();
        std::fs::create_dir_all(dir.path().join("r").join(RECORD_FILE)).unwrap();
        assert!(read_done(dir.path()).unwrap_err().0.contains(DONE_FILE));
        assert!(mark_done(dir.path(), "a", "d").is_err());
        assert!(
            read_record(dir.path(), "r")
                .unwrap_err()
                .0
                .contains(RECORD_FILE)
        );
        std::fs::remove_dir(dir.path().join(DONE_FILE)).unwrap();
        std::fs::write(dir.path().join(DONE_FILE), "{").unwrap();
        assert!(mark_done(dir.path(), "a", "d").is_err());
        let kept = std::fs::read_to_string(dir.path().join(DONE_FILE)).unwrap();
        assert_eq!(kept, "{");
    }

    #[test]
    fn a_done_list_that_is_no_object_reads_as_empty() {
        let dir = folder();
        std::fs::write(dir.path().join(DONE_FILE), "[1]").unwrap();
        assert!(read_done(dir.path()).unwrap().is_empty());
        std::fs::write(dir.path().join(DONE_FILE), r#"{"a": 1, "b": "x"}"#).unwrap();
        assert_eq!(read_done(dir.path()).unwrap().len(), 1);
    }

    #[test]
    fn a_record_round_trips_and_the_newest_run_is_found() {
        let dir = folder();
        let mut record = RunRecord::new("20260101-000000-1", "2026-01-01T00:00:00+0000");
        record.groups.push(GroupRecord {
            handles: vec!["s:x".to_owned()],
            group_id: "g".to_owned(),
            kind: "integrate".to_owned(),
            undone: false,
        });
        record.failures.push("é".to_owned());
        write_record(dir.path(), &record).unwrap();
        write_record(dir.path(), &RunRecord::new("20250101-000000-1", "s")).unwrap();
        assert_eq!(
            read_record(dir.path(), &record.run_id).unwrap(),
            Read::Record(record)
        );
        assert_eq!(
            last_run_id(dir.path()).as_deref(),
            Some("20260101-000000-1")
        );
        let text = std::fs::read_to_string(dir.path().join("20250101-000000-1").join(RECORD_FILE))
            .unwrap();
        assert!(text.contains("\"cost\": 0.0"));
    }

    #[test]
    fn a_record_python_refuses_is_missing_and_one_with_wrong_types_is_odd() {
        let dir = folder();
        let put = |text: &str| {
            std::fs::create_dir_all(dir.path().join("r")).unwrap();
            std::fs::write(dir.path().join("r").join(RECORD_FILE), text).unwrap();
            read_record(dir.path(), "r").unwrap()
        };
        assert_eq!(put("[]"), Read::Missing);
        assert_eq!(put(r#"{"run_id": "r"}"#), Read::Missing);
        assert_eq!(
            put(r#"{"run_id": "r", "started": "s", "groups": [{"handles": []}]}"#),
            Read::Missing
        );
        assert!(matches!(
            put(r#"{"run_id": "r", "started": "s", "cost": "x"}"#),
            Read::Odd(_)
        ));
        let newer = r#"{"run_id": "r", "started": "s", "future": 1, "groups": [{"handles": ["a"], "group_id": "g", "kind": "integrate", "extra": 0}]}"#;
        assert!(matches!(put(newer), Read::Record(record) if record.groups.len() == 1));
    }

    #[test]
    fn an_intent_is_written_once_read_back_and_deleted() {
        let dir = folder();
        let intent = Intent {
            group: "g".into(),
            synthesis: "s".into(),
            notes: vec![("n".into(), "d".into())],
            run_id: "r".into(),
        };
        assert_eq!(read_intent(dir.path()), Ok(None));
        write_intent(dir.path(), &intent).unwrap();
        assert!(matches!(write_intent(dir.path(), &intent), Err(Ok(_))));
        assert_eq!(read_intent(dir.path()), Ok(Some(intent)));
        delete_intent(dir.path()).unwrap();
        assert_eq!(read_intent(dir.path()), Ok(None));
    }

    #[test]
    fn an_intent_that_cannot_be_removed_is_an_error_and_a_missing_one_is_not() {
        let dir = folder();
        assert!(delete_intent(dir.path()).is_ok());
        std::fs::create_dir(dir.path().join(INTENT_FILE)).unwrap();
        assert!(delete_intent(dir.path()).is_err());
    }

    #[test]
    fn an_unreadable_or_odd_intent_is_an_error() {
        let dir = folder();
        for text in [
            "",
            "{",
            "[]",
            r#"{"group": "g", "synthesis": "s", "run_id": "r"}"#,
            r#"{"group": "g", "synthesis": "s", "run_id": "r", "notes": [{"handle": "h"}]}"#,
        ] {
            std::fs::write(dir.path().join(INTENT_FILE), text).unwrap();
            assert!(read_intent(dir.path()).is_err(), "{text:?}");
        }
    }
}
