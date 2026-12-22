//! The pure parts of one rewording pass: the state file, the run's fingerprint, the give-ups still to be marked,
//! whether a lesson may still be overwritten and the owner's sheet.

use super::super::groups::string;
use super::super::{FillRecord, Item, ProjectMemories, fill_records};
use super::{REWORD_ATTEMPTS, reword_key, reword_open, state};
use crate::memories::{Memory, version_list};
use crate::platform::file_journal::sha256_hex;
use crate::py::json::Mode;
use crate::py::json::value::PyValue;
use crate::py::squash;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::BuildHasher;

fn text(value: &str) -> PyValue {
    PyValue::Str(value.to_owned())
}

/// `reword-attempts.json`: the lessons' entries and the failed runs on one set of candidates.
#[derive(Debug, Clone, PartialEq)]
pub struct RewordState {
    /// A dict of the entries that are objects.
    pub lessons: PyValue,
    pub failures: i128,
    /// The candidates the failures were counted on, as read.
    pub fingerprint: PyValue,
}

impl RewordState {
    /// The state the file holds; `None` (missing, no JSON) and any part of an odd shape read as empty.
    #[must_use]
    pub fn read(data: Option<&PyValue>) -> Self {
        let lessons = match data.and_then(|d| d.get("lessons")) {
            Some(PyValue::Dict(pairs)) => pairs
                .iter()
                .filter(|(_, entry)| matches!(entry, PyValue::Dict(_)))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let failures = data.and_then(|d| d.get("failures"));
        let count = match failures.and_then(|f| f.get("count")) {
            Some(PyValue::Int(n)) if *n > 0 => *n,
            Some(PyValue::Bool(true)) => 1,
            _ => 0,
        };
        let fingerprint = failures.and_then(|f| f.get("fingerprint"));
        Self {
            lessons: PyValue::Dict(lessons),
            failures: count,
            fingerprint: fingerprint.cloned().unwrap_or(PyValue::Null),
        }
    }

    /// What `reword_candidates` and `reword_state_after` read.
    #[must_use]
    pub fn entries(&self) -> PyValue {
        PyValue::Dict(vec![("lessons".to_owned(), self.lessons.clone())])
    }

    /// The failures counted on another set of candidates do not hold for `fingerprint`.
    pub fn start(&mut self, fingerprint: &str) {
        if self.fingerprint != text(fingerprint) {
            self.failures = 0;
        }
    }

    pub fn failed(&mut self, fingerprint: &str) {
        self.failures = self.failures.saturating_add(1);
        self.fingerprint = text(fingerprint);
    }

    pub fn succeeded(&mut self) {
        self.failures = 0;
        self.fingerprint = PyValue::Null;
    }

    /// The file's text, as `json.dumps` writes it.
    #[must_use]
    pub fn dumps(&self) -> String {
        let failures = PyValue::Dict(vec![
            ("count".to_owned(), PyValue::Int(self.failures)),
            ("fingerprint".to_owned(), self.fingerprint.clone()),
        ]);
        PyValue::Dict(vec![
            ("lessons".to_owned(), self.lessons.clone()),
            ("failures".to_owned(), failures),
        ])
        .dumps(Mode::AsciiSurrogateEscape)
    }
}

/// The name of a set of candidates: each one's key and present version. `known` maps an id to its project's key.
#[must_use]
pub fn reword_fingerprint<S: BuildHasher>(
    items: &[Item<'_>],
    known: &HashMap<&str, Option<&str>, S>,
) -> String {
    let mut pairs: Vec<(String, String)> = items
        .iter()
        .filter_map(|(id, m)| {
            let project = known.get(id.as_str()).copied().flatten();
            let (on, _) = version_list(m).pop()?;
            Some((reword_key(project, &m.handle), on))
        })
        .collect();
    pairs.sort();
    let listed = pairs
        .into_iter()
        .map(|(key, on)| PyValue::List(vec![text(&key), text(&on)]))
        .collect();
    sha256_hex(
        PyValue::List(listed)
            .dumps(Mode::AsciiSurrogateEscape)
            .as_bytes(),
    )
}

/// The lessons the state counts [`REWORD_ATTEMPTS`] or more refusals for, on the present version, whose record
/// lacks the `reword failed` mark: each once, in the order met.
#[must_use]
pub fn reword_give_ups<'a>(
    found: &'a [ProjectMemories],
    global: &'a [Memory],
    state: &RewordState,
) -> Vec<FillRecord<'a>> {
    let entries = state.entries();
    let mut seen = HashSet::new();
    let mut out = fill_records(found, global);
    out.retain(|record| {
        let m = record.memory;
        let key = reword_key(record.project.map(|p| p.key.as_str()), &m.handle);
        let Some((on, _)) = version_list(m).pop() else {
            return false;
        };
        if seen.contains(&key) || m.reword_failed.as_ref() == Some(&on) {
            return false;
        }
        seen.insert(key.clone());
        state::refused(&entries, &key, &on) >= REWORD_ATTEMPTS
    });
    out
}

/// False when the lesson `before` was edited, kept or reworded since (`now` is its record as it is): the new
/// wording must not overwrite that.
#[must_use]
pub fn reword_still_open(now: Option<&Memory>, before: &Memory) -> bool {
    now.is_some_and(|now| {
        now.claim == before.claim
            && now.short == before.short
            && now.status == "active"
            && version_list(now)
                .last()
                .is_some_and(|(on, _)| reword_open(now, on))
    })
}

/// The reason the checking model gave for each id, the last one of an id holding.
#[must_use]
pub fn check_reasons(payload: &PyValue) -> HashMap<String, String> {
    let Some(PyValue::List(verdicts)) = payload.get("verdicts") else {
        return HashMap::new();
    };
    verdicts
        .iter()
        .filter_map(|v| {
            let id = v.get("id").and_then(string)?;
            Some((id, v.get("reason").and_then(string)?))
        })
        .collect()
}

/// One row of the sheet: id, claim, present short form, proposed one, outcome, the checker's reason.
pub type SheetRow<'a> = [Option<&'a str>; 6];

/// The Markdown table the owner reads.
#[must_use]
pub fn reword_sheet(rows: &[SheetRow<'_>]) -> String {
    let mut out =
        "| id | claim | present short form | proposed short form | outcome | checker's reason |\n\
                   |---|---|---|---|---|---|\n"
            .to_owned();
    for row in rows {
        let cells = row.map(|cell| squash(cell.unwrap_or_default()).replace('|', "\\|"));
        // writing into a String cannot fail
        let _ = writeln!(out, "| {} |", cells.join(" | "));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{RewordState, reword_sheet};
    use crate::py::json::value::parse_value;

    #[test]
    fn a_state_of_an_odd_shape_reads_as_empty() {
        for content in [
            "[1, 2]",
            "\"text\"",
            r#"{"lessons": [], "failures": 5}"#,
            r#"{"lessons": {"k": 5, "j": []}, "failures": {"count": "x", "fingerprint": 3}}"#,
            r#"{"lessons": 7, "failures": []}"#,
        ] {
            let held = parse_value(content).expect("held");
            let state = RewordState::read(held.as_ref());
            assert_eq!(state.failures, 0, "{content}");
            assert!(
                state.dumps().starts_with(r#"{"lessons": {}, "#),
                "{content}"
            );
        }
        assert_eq!(
            RewordState::read(None).dumps(),
            r#"{"lessons": {}, "failures": {"count": 0, "fingerprint": null}}"#
        );
    }

    #[test]
    fn failures_count_on_one_set_of_candidates_only() {
        let mut state = RewordState::read(None);
        state.failed("a");
        state.start("a");
        state.failed("a");
        assert_eq!(state.failures, 2);
        state.start("b");
        assert_eq!(state.failures, 0);
    }

    #[test]
    fn a_cell_is_one_line_with_its_bars_escaped() {
        let row = [Some("g:a"), Some("a |\n b"), None, None, Some("x"), None];
        assert!(reword_sheet(&[row]).ends_with("\n| g:a | a \\| b |  |  | x |  |\n"));
    }
}
