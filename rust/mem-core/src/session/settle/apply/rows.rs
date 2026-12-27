//! The rules each verdict row must pass (`verdicts.py::_Run._row` and the refusals it asks): a pure judgment of one
//! row against the memories and the pairs `pending` lists now, and the handles an earlier row already changed.
//!
//! A row whose action this port does not write exactly as Python does (`merge`, `supersede`, `distinct` through
//! their `*_deferral`), or a reason the scans do not clear, is [`Outcome::Defer`]: nothing here knows of a write.

use crate::memories::{
    Change, Memory, Merging, Outcome, distinct_deferral, flagged_words, pair_decision,
    supersede_deferral,
};
use crate::py::json::value::PyValue;
use crate::py::{squash, strip};
use crate::session::settle::found::{Found, newer_of, sides};
use std::collections::{HashMap, HashSet};

/// `verdicts.DECISIONS`.
const DECISIONS: &str = "merge, supersede, distinct, nothing";

/// A row of the file: the handles, the decision as written and the reason, its spaces squashed.
pub(super) struct Row {
    pub(super) number: usize,
    pub(super) a: String,
    pub(super) b: String,
    pub(super) decision: String,
    pub(super) reason: String,
}

/// What a row asks of its pair, with what the port decided beforehand.
pub(super) enum Action {
    /// The sum of the observations the merge writes, and the changes of a record from a session.
    Merge(u64, Vec<Change>),
    Supersede,
    Distinct,
}

/// The action a row asks for: the newer record, the older one (`verdicts._act` hands them to the action as it
/// needs them).
pub(super) struct Act<'m> {
    pub(super) row: Row,
    pub(super) newer: &'m Memory,
    pub(super) older: &'m Memory,
    pub(super) action: Action,
}

/// What a row comes to.
pub(super) enum Verdict<'m> {
    /// The line `refused\trow N\t...`.
    Refused(String),
    /// The reason was refused by the scans: the line, and Python's message for standard error.
    Barred(String, String),
    /// The pair is left as it is: the line, and the row for the bookkeeping.
    Nothing(Row, String),
    Act(Act<'m>),
}

/// `_parse_row`: the four texts of an object.
fn parse_row(number: usize, raw: &PyValue) -> Option<Row> {
    if !matches!(raw, PyValue::Dict(_)) {
        return None;
    }
    let text = |key: &str| raw.get(key).and_then(PyValue::as_text);
    let handle = |key: &str| {
        let text = strip(text(key)?);
        Some(text.strip_prefix("m:").unwrap_or(text).to_owned())
    };
    Some(Row {
        number,
        a: handle("a")?,
        b: handle("b")?,
        decision: text("decision")?.to_owned(),
        reason: squash(text("reason")?),
    })
}

/// The memories, the listing and the judged handles a run judges its rows against.
pub(super) struct Judge<'m> {
    by_handle: HashMap<&'m str, &'m Memory>,
    listed: HashSet<(String, String)>,
    judged: HashSet<String>,
    merging: Merging<'m>,
}

impl<'m> Judge<'m> {
    pub(super) fn new(
        memories: &'m [Memory],
        listing: &[Found],
        judged: HashSet<String>,
        merging: Merging<'m>,
    ) -> Self {
        Self {
            by_handle: memories.iter().map(|m| (m.handle.as_str(), m)).collect(),
            listed: listing
                .iter()
                .map(|pair| {
                    let (first, second) = sides(&pair.a, &pair.b);
                    (first.to_owned(), second.to_owned())
                })
                .collect(),
            judged,
            merging,
        }
    }

    /// `newer_first`: `(newer, older)`, or `None` when it cannot be told.
    fn order(&self, a: &str, b: &str) -> Option<(&'m Memory, &'m Memory)> {
        let (a, b) = (self.by_handle[a], self.by_handle[b]);
        let judged: HashSet<&str> = self.judged.iter().map(String::as_str).collect();
        let newer = newer_of(a, b, &judged)?;
        Some(if std::ptr::eq(newer, a) {
            (a, b)
        } else {
            (b, a)
        })
    }

    /// The sides of a pair `left` logs: the newer first, `(b, a)` when it cannot be told.
    pub(super) fn sides_of(&self, a: &str, b: &str) -> (&'m Memory, &'m Memory) {
        self.order(a, b)
            .unwrap_or((self.by_handle[b], self.by_handle[a]))
    }

    /// The refusals before the reason is scanned: the decision, the pair, a record already touched, the reason, flagged words.
    fn refusal(&self, row: &Row, touched: &HashSet<String>) -> Option<String> {
        let (first, second) = sides(&row.a, &row.b);
        let pair = (first.to_owned(), second.to_owned());
        if !["merge", "supersede", "distinct", "nothing"].contains(&row.decision.as_str()) {
            return Some(format!("decision must be one of {DECISIONS}"));
        }
        if !self.listed.contains(&pair) || row.a == row.b {
            return Some(format!(
                "m:{} and m:{} are not a pair waiting for a decision",
                row.a, row.b
            ));
        }
        if touched.contains(&row.a) || touched.contains(&row.b) {
            return Some("one of the memories was already changed by an earlier row".to_owned());
        }
        if row.decision != "nothing" && row.reason.is_empty() {
            return Some("a reason is needed".to_owned());
        }
        let flagged = flagged_words(
            &self.by_handle[row.a.as_str()].claim,
            &self.by_handle[row.b.as_str()].claim,
        );
        if row.decision == "merge" && !flagged.is_empty() {
            return Some(format!(
                "the claims differ in {}: they may be opposites or different versions; only supersede, distinct or nothing are allowed",
                flagged.join(", ")
            ));
        }
        None
    }

    /// `_Run._row`. `touched` holds the handles earlier rows changed; `reason_ok` is the scan of a reason (`Some`
    /// is the message of a reason the scans refuse).
    ///
    /// # Errors
    /// [`Outcome::Defer`] for what the port does not do exactly as Python.
    pub(super) fn judge(
        &self,
        number: usize,
        raw: &PyValue,
        touched: &HashSet<String>,
        reason_ok: &mut dyn FnMut(&str) -> Result<Option<String>, Outcome>,
    ) -> Result<Verdict<'m>, Outcome> {
        let Some(row) = parse_row(number, raw) else {
            return Ok(Verdict::Refused(format!(
                "refused\trow {number}\ta row needs a, b, decision and reason as text"
            )));
        };
        let refused = |why: String| Ok(Verdict::Refused(format!("refused\trow {number}\t{why}")));
        if let Some(why) = self.refusal(&row, touched) {
            return refused(why);
        }
        if row.decision == "nothing" {
            let line = format!(
                "applied\trow {number}\tnothing: m:{} and m:{} left as they are",
                row.a, row.b
            );
            return Ok(Verdict::Nothing(row, line));
        }
        if let Some(stderr) = reason_ok(&row.reason)? {
            let line =
                format!("refused\trow {number}\tthe reason was refused (secret or forbidden term)");
            return Ok(Verdict::Barred(line, stderr));
        }
        // distinct: the order carries no meaning
        let told = self.order(&row.a, &row.b);
        if row.decision != "distinct" && told.is_none() {
            return refused(
                "cannot tell which is newer (same creation date, both or neither judged): only distinct or nothing are allowed".to_owned(),
            );
        }
        let (newer, older) = told.unwrap_or_else(|| self.sides_of(&row.a, &row.b));
        let action = match row.decision.as_str() {
            "merge" => {
                let (observed, session) = pair_decision(&self.merging, newer, older)?;
                Action::Merge(observed, session)
            }
            "supersede" => {
                supersede_deferral(self.merging.store, older, newer)?;
                Action::Supersede
            }
            _ => {
                distinct_deferral(self.merging.store, older, newer)?;
                Action::Distinct
            }
        };
        Ok(Verdict::Act(Act {
            row,
            newer,
            older,
            action,
        }))
    }
}
