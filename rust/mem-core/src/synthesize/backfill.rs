//! The backfill's rows and table, and the lines it proposes (`backfill.py` `_backfill_row`, `backfill_table`,
//! `_unit_text`, `_proposals`).

use super::select::Selected;
use super::table::{MemCheck, aligned};
use crate::py;

/// The header of the backfill table (`BACKFILL_HEADER`).
pub const HEADER: [&str; 12] = [
    "synthesis",
    "parts",
    "units",
    "proposed",
    "applied",
    "refused",
    "none",
    "unreadable",
    "repeated",
    "mem check",
    "cost USD",
    "status",
];

/// One synthesis's row (`_backfill_row`'s dict).
#[derive(Debug, Clone, PartialEq)]
pub struct BackfillRow {
    pub synthesis: String,
    pub parts: usize,
    pub units: usize,
    pub proposed: usize,
    pub applied: usize,
    pub refused: usize,
    pub none: usize,
    pub unreadable: usize,
    pub repeated: usize,
    pub mem_check: MemCheck,
    pub cost: f64,
    pub status: String,
}

/// `_backfill_row`: a row with its counts at zero.
#[must_use]
pub fn backfill_row(handle: &str, parts: usize, units: usize, status: &str) -> BackfillRow {
    BackfillRow {
        synthesis: handle.to_owned(),
        parts,
        units,
        proposed: 0,
        applied: 0,
        refused: 0,
        none: 0,
        unreadable: 0,
        repeated: 0,
        mem_check: MemCheck::NotRun,
        cost: 0.0,
        status: status.to_owned(),
    }
}

/// `backfill_table`: the rows aligned, and a `total` line of the counts and the cost.
#[must_use]
pub fn backfill_table(rows: &[BackfillRow]) -> String {
    let counts = |row: &BackfillRow| {
        [
            row.parts,
            row.units,
            row.proposed,
            row.applied,
            row.refused,
            row.none,
            row.unreadable,
            row.repeated,
        ]
    };
    let mut lines = vec![HEADER.iter().map(|h| (*h).to_owned()).collect::<Vec<_>>()];
    for row in rows {
        let mut line = vec![row.synthesis.clone()];
        line.extend(counts(row).map(|n| n.to_string()));
        line.extend([
            row.mem_check.to_string(),
            format!("{:.3}", row.cost),
            row.status.clone(),
        ]);
        lines.push(line);
    }
    let mut total = vec!["total".to_owned()];
    total.extend((0..8).map(|at| {
        rows.iter()
            .map(|r| counts(r)[at])
            .sum::<usize>()
            .to_string()
    }));
    let cost = rows.iter().fold(0.0, |sum, r| sum + r.cost);
    total.extend([String::new(), format!("{cost:.3}"), String::new()]);
    lines.push(total);
    aligned(&lines)
}

/// `_unit_text`: the plain text of unit `number` of `part`, `?` when the part or the unit is not there.
fn unit_text<'a>(chosen: &'a [Selected], part: &str, number: i128) -> &'a str {
    chosen
        .iter()
        .find(|p| p.handle == part)
        .and_then(|p| {
            p.units
                .iter()
                .find(|u| i128::try_from(u.n).is_ok_and(|n| n == number))
        })
        .map_or("?", |u| &u.plain)
}

/// What `_proposals` makes of an answer's lines.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Proposals {
    /// The `mem synthesis refs` proposal lines: `<part> | <number> | add <target>`.
    pub lines: Vec<String>,
    /// The answers that said `none`: the count for the row.
    pub none: usize,
    /// One log line for each of them.
    pub logs: Vec<String>,
}

/// `_proposals`: the proposal lines of the answer's `(part, number, target)` entries, and the `none` ones counted
/// and logged with the text of their unit.
#[must_use]
pub fn proposals(handle: &str, chosen: &[Selected], found: &[(String, i128, String)]) -> Proposals {
    let mut out = Proposals::default();
    for (part, number, target) in found {
        if target == "none" {
            out.none += 1;
            let text = py::squash(unit_text(chosen, part, *number));
            out.logs
                .push(format!("{handle}: none: {part} | {number} | {text}"));
        } else {
            out.lines.push(format!("{part} | {number} | add {target}"));
        }
    }
    out
}
