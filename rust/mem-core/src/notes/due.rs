//! The notes due for review: llm knowledge notes not updated within a year, and llm web literature not read
//! within half a year (`notes/due.py`: `due_counts`, `_retest_lines`, `_reread_lines`; `notes/note.py`:
//! `load_topics`, `ancestors`, `descendants`, `root_of`).

pub(in crate::notes) mod requirements;

use super::Note;
use super::discover::discover_notes;
use super::meta::get;
use super::topics::{Topics, TopicsError};
use crate::files;
use crate::py::dates::{epoch_days, iso_date};
use crate::yaml::Value;
use std::collections::HashSet;
use std::path::Path;

const MODEL_SPECIFIC_ROOT: &str = "llm";
const RETEST_DAYS: i64 = 365;
const REREAD_DAYS: i64 = 182;

fn text<'a>(meta: &'a Value, key: &str) -> Option<&'a str> {
    match get(meta, key) {
        Some(Value::Str(s)) => Some(s),
        _ => None,
    }
}

/// `_iso_date` of a text: days since the epoch of a `YYYY-MM-DD` that is a real date.
pub(in crate::notes) fn iso_days(value: &str) -> Option<i64> {
    let shaped = value.len() == 10
        && value.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    shaped
        .then(|| iso_date(value).ok())
        .flatten()
        .and_then(|d| epoch_days(&d))
}

/// Whether `note` is a note of `kind` under `home` that lists a topic of `scope`, with its `field` (a real date) and
/// the day of it.
fn due_day<'a>(
    note: &'a Note,
    kind: &str,
    home: &str,
    scope: &HashSet<&str>,
    field: &str,
) -> Option<(&'a str, i64)> {
    let meta = &note.meta;
    if note.kind != kind || note.error.is_some() || !note.rel.starts_with(home) {
        return None;
    }
    let Some(Value::List(listed)) = get(meta, "topics") else {
        return None;
    };
    let date = text(meta, field)?;
    let day = iso_days(date)?;
    listed
        .iter()
        .any(|t| matches!(t, Value::Str(s) if scope.contains(s.as_str())))
        .then_some((date, day))
}

/// The notes due for re-testing and re-reading, as (path, date) in path order.
type Due = Vec<(String, String)>;

/// One scan of the notes below `root` for the llm notes older than the limits on `today`.
fn due_notes(root: &Path, today: i64) -> Result<(Due, Due), TopicsError> {
    let topics = Topics::load_ignoring_odd_ids(root)?;
    if !topics.contains(MODEL_SPECIFIC_ROOT) {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut scope: HashSet<&str> = HashSet::from([MODEL_SPECIFIC_ROOT]);
    scope.extend(topics.descendants(MODEL_SPECIFIC_ROOT));
    let domain = topics.root_of(MODEL_SPECIFIC_ROOT);
    let knowledge = format!("knowledge/{domain}/");
    let literature = format!("literature/{domain}/");
    let (mut retests, mut rereads) = (Vec::new(), Vec::new());
    for note in discover_notes(root) {
        let older = |due: Option<(&str, i64)>, limit: i64| {
            due.filter(|(_, day)| today - day > limit)
                .map(|(date, _)| (note.rel.clone(), date.to_owned()))
        };
        retests.extend(older(
            due_day(&note, "knowledge", &knowledge, &scope, "updated"),
            RETEST_DAYS,
        ));
        if text(&note.meta, "kind") == Some("web") {
            rereads.extend(older(
                due_day(&note, "literature", &literature, &scope, "added"),
                REREAD_DAYS,
            ));
        }
    }
    Ok((retests, rereads))
}

/// `due_counts`: (notes to re-test, notes to re-read) from one scan of the notes below `root`.
#[must_use]
pub fn due_counts(root: &Path, today: &str) -> (usize, usize) {
    let Some(today) = epoch_days(today) else {
        return (0, 0);
    };
    due_notes(root, today).map_or((0, 0), |(retests, rereads)| (retests.len(), rereads.len()))
}

/// `due_requirements + due_retests + due_rereads`: the lines `mem review` prints on the day `today` (a real
/// `YYYY-MM-DD`). `None` for what Python must judge: a topics file or a requirements file whose `stat` raises, a
/// topics file this port does not read, a path with an invalid-byte stand-in (Python cannot always print it).
#[must_use]
pub fn review_lines(root: &Path, today: &str) -> Option<Vec<String>> {
    let today = epoch_days(today)?;
    if ["topics.yaml", "docs/requirements.md"]
        .iter()
        .any(|name| files::stat_raises(&root.join(name)))
    {
        return None;
    }
    let (retests, rereads) = match due_notes(root, today) {
        Ok(due) => due,
        // `load_topics` raises `FrontmatterError` for these, which the query reads as no topics
        Err(TopicsError::Message(_)) => (Vec::new(), Vec::new()),
        Err(TopicsError::Unsupported) => return None,
    };
    let lines: Vec<String> = requirements::due_lines(root, today)
        .into_iter()
        .chain(retests.into_iter().map(|(rel, date)| {
            format!("{rel}:1: re-test: updated {date}; advice that depends on model behaviour ages (spec 5.4)")
        }))
        .chain(rereads.into_iter().map(|(rel, date)| {
            format!("{rel}:1: re-read: added {date}; vendor documentation changes (spec 5.3)")
        }))
        .collect();
    let printable = lines.iter().all(|line| {
        line.chars()
            .all(|c| crate::py::json::surrogate_of(c).is_none())
    });
    printable.then_some(lines)
}
