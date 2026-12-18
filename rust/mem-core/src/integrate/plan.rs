//! Placement rows a model session proposed, checked against what it was offered, and the two sessions' agreement
//! (`plan.py`), with what the sessions read (`place_input` of `entry/integrate.py`). The answer is data: a row is kept
//! only when every field matches an offered note, part and fingerprint.

use super::answers::row_of;
use crate::notes::{Action, Row};
use crate::py;
use crate::py::json::Mode;
use crate::py::json::value::PyValue;
use std::collections::{BTreeMap, BTreeSet};

/// One part as the session saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartInfo {
    pub fingerprint: String,
    pub units: usize,
}

/// What the session saw: note handles, and parts keyed `s:HANDLE#SECTION`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    pub notes: BTreeSet<String>,
    pub parts: BTreeMap<String, PartInfo>,
}

/// One note of a candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub handle: String,
    pub digest: String,
    pub claim: String,
}

/// One part of a candidate: its units stay the values `mem` printed (they go to the session as they came).
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub section: String,
    pub fingerprint: String,
    pub units: Vec<PyValue>,
}

/// One synthesis of `mem synthesis integrate --candidates`.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub synthesis: String,
    pub notes: Vec<Note>,
    pub parts: Vec<Part>,
}

fn text(value: Option<&PyValue>, what: &str) -> Result<String, String> {
    match value {
        Some(PyValue::Str(text)) => Ok(text.clone()),
        _ => Err(format!("a candidate without a text {what}")),
    }
}

fn list<'a>(value: Option<&'a PyValue>, what: &str) -> Result<&'a [PyValue], String> {
    match value {
        Some(PyValue::List(items)) => Ok(items),
        _ => Err(format!("a candidate without a list of {what}")),
    }
}

/// The candidates of the JSON `mem synthesis integrate --candidates` printed.
///
/// # Errors
/// What in a candidate is not the shape Python's code reads (it dies of a `KeyError` or `TypeError` there).
pub fn candidates_of(value: &PyValue) -> Result<Vec<Candidate>, String> {
    let PyValue::List(items) = value else {
        return Err("the candidates are no list".to_owned());
    };
    items
        .iter()
        .map(|item| {
            let synthesis = text(item.get("synthesis"), "synthesis")?;
            let notes = list(item.get("notes"), "notes")?
                .iter()
                .map(|note| {
                    Ok(Note {
                        handle: text(note.get("handle"), "note handle")?,
                        digest: text(note.get("digest"), "note digest")?,
                        claim: text(note.get("claim"), "note claim")?,
                    })
                })
                .collect::<Result<_, String>>()?;
            let parts = list(item.get("parts"), "parts")?
                .iter()
                .map(|part| {
                    Ok(Part {
                        section: text(part.get("section"), "section")?,
                        fingerprint: text(part.get("fingerprint"), "fingerprint")?,
                        units: list(part.get("units"), "units")?.to_vec(),
                    })
                })
                .collect::<Result<_, String>>()?;
            Ok(Candidate {
                synthesis,
                notes,
                parts,
            })
        })
        .collect()
}

/// `offered_of`: what a candidate offered the session.
#[must_use]
pub fn offered_of(cand: &Candidate) -> Offered {
    Offered {
        notes: cand.notes.iter().map(|n| n.handle.clone()).collect(),
        parts: cand
            .parts
            .iter()
            .map(|p| {
                (
                    format!("s:{}#{}", cand.synthesis, p.section),
                    PartInfo {
                        fingerprint: p.fingerprint.clone(),
                        units: p.units.len(),
                    },
                )
            })
            .collect(),
    }
}

/// Whether `unit` (a number as written, no leading zero) is between 1 and `units`.
fn unit_in_range(unit: &str, units: usize) -> bool {
    unit.parse::<usize>()
        .is_ok_and(|number| (1..=units).contains(&number))
}

fn refusal(row: &Row, offered: &Offered, placed: &BTreeSet<String>) -> Option<String> {
    let note = &row.note;
    if !offered.notes.contains(note) {
        return Some(format!("{note}: not offered"));
    }
    let Some(part) = offered.parts.get(&row.target) else {
        return Some(format!("{note}: part not offered"));
    };
    if row.fingerprint != part.fingerprint {
        return Some(format!("{note}: part changed since it was read"));
    }
    if let Action::Unit(unit) = &row.action
        && !unit_in_range(unit, part.units)
    {
        return Some(format!("{note}: no such unit {unit}"));
    }
    placed
        .contains(note)
        .then(|| format!("{note}: placed twice"))
}

/// `placement_rows`: the kept rows and one refusal line per dropped row; `none` and `#` lines produce nothing.
#[must_use]
pub fn placement_rows(lines: &[String], offered: &Offered) -> (Vec<Row>, Vec<String>) {
    let (mut kept, mut refused) = (Vec::new(), Vec::new());
    let mut placed: BTreeSet<String> = BTreeSet::new();
    for line in lines {
        let text = py::strip(line);
        if text == "none" || text.starts_with('#') {
            continue;
        }
        let Some(row) = row_of(text) else {
            refused.push("malformed row".to_owned());
            continue;
        };
        if let Some(reason) = refusal(&row, offered, &placed) {
            refused.push(reason);
            continue;
        }
        placed.insert(row.note.clone());
        kept.push(row);
    }
    (kept, refused)
}

struct Scan {
    accepted: Vec<Row>,
    none: bool,
    prose: bool,
    ignored: Vec<String>,
}

/// `_LABEL.sub("", text, count=1)` when it matches at the start: `\s*row:\s*`, ignoring case.
fn without_label(text: &str) -> &str {
    let rest = text.trim_start_matches(py::is_space);
    match rest.get(..4) {
        Some(head) if head.eq_ignore_ascii_case("row:") => {
            rest[4..].trim_start_matches(py::is_space)
        }
        _ => text,
    }
}

fn scan(rows: &[Row], check_answer: &str) -> Scan {
    let mut found = Scan {
        accepted: Vec::new(),
        none: false,
        prose: false,
        ignored: Vec::new(),
    };
    for raw in py::splitlines(check_answer) {
        let text = py::strip(raw);
        if text.is_empty() || text.starts_with("```") {
            continue;
        }
        if text == "none" {
            found.none = true;
            continue;
        }
        match row_of(without_label(text)) {
            Some(row) if rows.contains(&row) => found.accepted.push(row),
            _ => {
                found.ignored.push(text.to_owned());
                found.prose = found.prose || !text.contains(" | ");
            }
        }
    }
    found
}

/// `agreed`: the rows the check answer lists too (stray lines are ignored, a `row:` label is stripped first), in the
/// order proposed. `None` when the answer decided nothing, `none` comes with a row, or a line is prose.
#[must_use]
pub fn agreed(rows: &[Row], check_answer: &str) -> Option<Vec<Row>> {
    let found = scan(rows, check_answer);
    if found.prose
        || (found.none && !found.accepted.is_empty())
        || !(found.none || !found.accepted.is_empty())
    {
        return None;
    }
    Some(
        rows.iter()
            .filter(|row| found.accepted.contains(row))
            .cloned()
            .collect(),
    )
}

/// `ignored_lines`: the lines of the check answer [`agreed`] ignored, for the log.
#[must_use]
pub fn ignored_lines(rows: &[Row], check_answer: &str) -> Vec<String> {
    scan(rows, check_answer).ignored
}

/// `row_line`: the row as a line of a rows file.
#[must_use]
pub fn row_line(row: &Row) -> String {
    let action = match &row.action {
        Action::Append => "append".to_owned(),
        Action::Unit(number) => format!("unit {number}"),
    };
    format!(
        "{} | {} | {action} | {}",
        row.note, row.target, row.fingerprint
    )
}

fn pair(key: &str, value: PyValue) -> (String, PyValue) {
    (key.to_owned(), value)
}

fn string(text: &str) -> PyValue {
    PyValue::Str(text.to_owned())
}

/// `place_input`: what the place session reads (the object, to be dumped by the caller).
#[must_use]
pub fn place_input(cand: &Candidate) -> PyValue {
    let notes = cand
        .notes
        .iter()
        .map(|n| {
            PyValue::Dict(vec![
                pair("note", string(&n.handle)),
                pair("claim", string(&n.claim)),
            ])
        })
        .collect();
    let parts = cand
        .parts
        .iter()
        .map(|p| {
            PyValue::Dict(vec![
                pair(
                    "part",
                    string(&format!("s:{}#{}", cand.synthesis, p.section)),
                ),
                pair("fingerprint", string(&p.fingerprint)),
                pair("units", PyValue::List(p.units.clone())),
            ])
        })
        .collect();
    PyValue::Dict(vec![
        pair("synthesis", string(&cand.synthesis)),
        pair("notes", PyValue::List(notes)),
        pair("parts", PyValue::List(parts)),
    ])
}

/// `len(json.dumps(place_input(cand), ensure_ascii=False))`, in characters.
#[must_use]
pub fn place_input_size(cand: &Candidate) -> usize {
    place_input(cand).dumps(Mode::Utf8).chars().count()
}

#[cfg(test)]
mod tests {
    use super::{Offered, PartInfo, agreed, ignored_lines, placement_rows};
    use crate::integrate::answers::row_of;
    use std::collections::{BTreeMap, BTreeSet};

    const A: &str = "n1 | s:x#p | append | 0123456789";
    const B: &str = "n2 | s:x#p | unit 2 | 0123456789";

    fn offered() -> Offered {
        Offered {
            notes: BTreeSet::from(["n1".to_owned(), "n2".to_owned()]),
            parts: BTreeMap::from([(
                "s:x#p".to_owned(),
                PartInfo {
                    fingerprint: "0123456789".to_owned(),
                    units: 2,
                },
            )]),
        }
    }

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn rows_are_kept_or_refused_with_the_reason() {
        let (kept, refused) = placement_rows(
            &lines(&[
                "none",
                "# c",
                A,
                A,
                "n3 | s:x#p | append | 0123456789",
                "n2 | s:y#p | append | 0123456789",
                "n2 | s:x#p | append | abcdef0123",
                "n2 | s:x#p | unit 3 | 0123456789",
                "junk",
                B,
            ]),
            &offered(),
        );
        assert_eq!(kept.len(), 2);
        assert_eq!(
            refused,
            [
                "n1: placed twice",
                "n3: not offered",
                "n2: part not offered",
                "n2: part changed since it was read",
                "n2: no such unit 3",
                "malformed row",
            ]
        );
    }

    #[test]
    fn the_check_answer_keeps_only_proposed_rows() {
        let rows = [row_of(A).unwrap(), row_of(B).unwrap()];
        let kept = |answer: &str| agreed(&rows, answer).map(|each| each.len());
        assert_eq!(kept(&format!("```\nrow: {A}\n```")), Some(1));
        assert_eq!(kept(&format!("ROW:{B}\n{A}")), Some(2));
        assert_eq!(kept("none"), Some(0));
        assert_eq!(kept(&format!("none\n{A}")), None);
        assert_eq!(kept("Rejected:"), None);
        assert_eq!(kept("x | y | z"), None);
        assert_eq!(
            kept(&format!("{A}\nn9 | s:x#p | append | 0123456789")),
            Some(1)
        );
        assert_eq!(
            ignored_lines(&rows, &format!("{A}\nn9 | s:x#p | append | 0123456789")),
            ["n9 | s:x#p | append | 0123456789"]
        );
    }
}
