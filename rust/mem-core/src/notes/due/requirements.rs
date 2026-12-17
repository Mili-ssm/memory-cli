//! The concrete requirements due for review (`notes/due.py`: `_requirement_rows`, `_split_cells`,
//! `due_requirements`): the rows of `docs/requirements.md` whose `Review by` date has come.

use super::iso_days;
use crate::notes::discover::read_text;
use crate::py;
use std::path::Path;

pub(in crate::notes) const REQUIREMENTS: &str = "docs/requirements.md";
/// Cells of a concrete requirement row: ID, Requirement, Serves, Rests on, Revisit when, Review by.
pub(in crate::notes) const REQUIREMENT_CELLS: usize = 6;

/// `fullmatch(r"<prefix>-[0-9]+")`.
pub(in crate::notes) fn is_id(cell: &str, prefix: &str) -> bool {
    cell.strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Cells of a table row, split on `|` outside inline code spans (`_split_cells`).
fn split_cells(line: &str) -> Vec<&str> {
    let line = py::strip(line);
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let bytes = line.as_bytes();
    let (mut cells, mut start, mut i) = (Vec::new(), 0, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'`' => {
                let run = bytes[i..].iter().take_while(|b| **b == b'`').count();
                let ticks = &line[i..i + run];
                i = match line[i + run..].find(ticks) {
                    Some(close) => i + run + close + run,
                    None => i + run,
                };
            }
            b'|' => {
                cells.push(py::strip(&line[start..i]));
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    cells.push(py::strip(&line[start..]));
    cells
}

/// A table row of `docs/requirements.md` whose first cell is an `I-n` or `C-n` id (`_requirement_rows`).
pub(in crate::notes) struct Row<'a> {
    pub line: usize,
    pub cells: Vec<&'a str>,
}

/// The text of `docs/requirements.md`; empty for a file that is absent or cannot be read (`_requirement_rows` is
/// `None` then, and no rule finds a row).
pub(in crate::notes) fn text_of(root: &Path) -> String {
    let path = root.join(REQUIREMENTS);
    if !crate::files::is_file(&path) {
        return String::new();
    }
    read_text(&path).unwrap_or_default()
}

/// The rows of the file `text`, in file order (`_requirement_rows`).
pub(in crate::notes) fn rows(text: &str) -> Vec<Row<'_>> {
    let mut found = Vec::new();
    for (index, line) in text.split('\n').enumerate() {
        if !line.trim_start_matches(py::is_space).starts_with('|') {
            continue;
        }
        let cells = split_cells(line);
        if is_id(cells[0], "I") || is_id(cells[0], "C") {
            found.push(Row {
                line: index + 1,
                cells,
            });
        }
    }
    found
}

/// The `due_requirements` lines for the day `today` (days since the epoch), in file order. The file being absent or
/// unreadable is no line.
pub(super) fn due_lines(root: &Path, today: i64) -> Vec<String> {
    let text = text_of(root);
    rows(&text)
        .iter()
        .filter(|row| is_id(row.cells[0], "C") && row.cells.len() == REQUIREMENT_CELLS)
        .filter(|row| iso_days(row.cells[5]).is_some_and(|due| due <= today))
        .map(|row| {
            format!(
                "{REQUIREMENTS}:{}: {} due for review since {}: {}",
                row.line, row.cells[0], row.cells[5], row.cells[1]
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{is_id, split_cells};

    #[test]
    fn cells_split_outside_code_spans_only() {
        assert_eq!(
            split_cells("| a | `b|c` | `` x`|y `` |"),
            ["a", "`b|c`", "`` x`|y ``"]
        );
        assert_eq!(split_cells("a||b"), ["a", "", "b"]);
        assert_eq!(split_cells("| `open | b |"), ["`open", "b"]);
    }

    #[test]
    fn ids_are_a_letter_a_dash_and_ascii_digits() {
        assert!(is_id("C-12", "C"));
        assert!(!is_id("C-", "C"));
        assert!(!is_id("C-1a", "C"));
        assert!(!is_id("I-1", "C"));
        assert!(!is_id("C-\u{661}", "C"));
    }
}
