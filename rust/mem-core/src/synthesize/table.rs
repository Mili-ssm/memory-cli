//! The columns every table of a run prints (`run.py` `_aligned`) and the exit code of `mem check` they hold.

use std::fmt;

/// The `mem check` column: `-` before the check ran, then its exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemCheck {
    NotRun,
    Exit(i32),
}

impl fmt::Display for MemCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MemCheck::NotRun => f.write_str("-"),
            MemCheck::Exit(code) => write!(f, "{code}"),
        }
    }
}

/// `_aligned`: the lines as columns padded to the widest cell (in characters); the first line is the header, and
/// each line loses the white space at its end.
#[must_use]
pub fn aligned(lines: &[Vec<String>]) -> String {
    let columns = lines.first().map_or(0, Vec::len);
    let widths: Vec<usize> = (0..columns)
        .map(|at| {
            lines
                .iter()
                .map(|line| line[at].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    lines
        .iter()
        .map(|line| {
            let padded: Vec<String> = line
                .iter()
                .zip(&widths)
                .map(|(cell, &width)| {
                    let fill = width.saturating_sub(cell.chars().count());
                    format!("{cell}{}", " ".repeat(fill))
                })
                .collect();
            padded
                .join("  ")
                .trim_end_matches(crate::py::is_space)
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
