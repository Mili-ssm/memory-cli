//! The rows of a verdicts file one after the other, each written before the next is judged (`_Run.run_rows`,
//! `_apply`, `_record`): the action it asks for through `merge_pair`, `supersede_pair` or `distinct_pair`, the sha of both files before and after, and
//! the line it appends to `.settle-log`.
//!
//! A failure of the action is a `failed` row, with `"partial": true` in the log, when it changed a record, and a
//! refused row when it changed none. A write that fails outside the action ends the command, as Python's does.

use super::log::{Settling, line};
use super::rows::{Act, Action, Judge, Verdict};
use crate::files::io_error;
use crate::memories::{
    Memory, Outcome, PairFailure, distinct_pair, done, merge_pair, screen_refusing, supersede_pair,
};
use crate::platform::file_journal::sha256_hex;
use crate::platform::safe_io;
use crate::py::json::value::PyValue;
use crate::session::settle::{LOG_NAME, Request};
use crate::usage;
use std::collections::HashSet;
use std::path::Path;

/// What the rows share while they run.
pub(super) struct Run<'a> {
    pub(super) folder: &'a Path,
    pub(super) request: &'a Request<'a>,
    pub(super) judge: Judge<'a>,
    touched: HashSet<String>,
    /// The pairs a row decided (`applied`), as `(first, second)` in code point order.
    pub(super) decided: HashSet<(String, String)>,
    pub(super) lines: Vec<String>,
    /// What Python prints on standard error while the rows run: the refusals of the scans.
    pub(super) stderr: String,
    /// The number of the last settling logged.
    pub(super) seq: i64,
}

/// `_settle_reason_ok`: no secret and no forbidden term. The list of terms is made when there is none, as Python
/// does on its first scan.
/// `Some` is the refusal Python prints on standard error.
///
/// # Errors
/// [`Outcome::Defer`] for what the scans cannot judge or a list that cannot be made.
pub(super) fn reason_ok(request: &Request, reason: &str) -> Result<Option<String>, Outcome> {
    match screen_refusing(request.env, (&[reason], &[reason]), "lesson", true, false) {
        Ok(screened) => screened.make_list().map(|()| None),
        Err(Outcome::Done { stderr, .. }) => Ok(Some(stderr)),
        Err(other) => Err(other),
    }
}

fn io_failure(path: &Path, error: &std::io::Error) -> Outcome {
    done(
        String::new(),
        format!("mem: {}\n", io_error(path, error).message),
        2,
    )
}

/// An exception Python does not turn into a row (`verdicts._is_fatal`): the command stops with its traceback, and
/// the state is not written. The text of a traceback is not reproduced; only a record changed under the lock by
/// another writer gets here.
fn raised(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 1)
}

fn sha_of(memory: &Memory) -> Result<String, Outcome> {
    let path = memory.path.as_deref().unwrap_or(Path::new(""));
    std::fs::read(path)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|error| io_failure(path, &error))
}

impl<'a> Run<'a> {
    pub(super) fn new(
        folder: &'a Path,
        request: &'a Request<'a>,
        judge: Judge<'a>,
        seq: i64,
    ) -> Self {
        Self {
            folder,
            request,
            judge,
            touched: HashSet::new(),
            decided: HashSet::new(),
            lines: Vec::new(),
            stderr: String::new(),
            seq,
        }
    }

    /// `_Run._row`.
    ///
    /// # Errors
    /// The answer of a command that ends here: a write that failed outside the merge, or an exception Python does
    /// not turn into a row. A deferral cannot come from `judge` here (see `under_lock`).
    pub(super) fn row(&mut self, number: usize, raw: &PyValue) -> Result<(), Outcome> {
        let request = self.request;
        let verdict = self
            .judge
            .judge(number, raw, &self.touched, &mut |reason| {
                reason_ok(request, reason)
            })?;
        match verdict {
            Verdict::Refused(line) => self.lines.push(line),
            Verdict::Barred(line, stderr) => {
                self.lines.push(line);
                self.stderr.push_str(&stderr);
            }
            Verdict::Nothing(row, line) => {
                self.decided.insert(sorted_pair(&row.a, &row.b));
                self.lines.push(line);
            }
            Verdict::Act(act) => self.act(&act)?,
        }
        Ok(())
    }

    /// The action of a row, through the code of `mem merge`, `mem supersede` or `mem distinct` (`verdicts._act`).
    fn attempt(&self, act: &Act) -> Result<String, PairFailure> {
        let (newer, older) = (act.newer, act.older);
        let now = usage::utc_stamp(self.request.env);
        let (today, now) = (self.request.today, now.as_str());
        match &act.action {
            Action::Merge(observed, session) => {
                merge_pair(newer, older, *observed, session, (today, now))
            }
            Action::Supersede => supersede_pair(older, newer, today, now),
            Action::Distinct => distinct_pair(older, newer, today, now),
        }
    }

    /// `_apply`.
    fn act(&mut self, act: &Act) -> Result<(), Outcome> {
        let Act {
            row,
            newer: keep,
            older: drop,
            ..
        } = act;
        let before = [sha_of(keep)?, sha_of(drop)?];
        let result = self.attempt(act);
        let mut files = Vec::new();
        for (memory, before) in [keep, drop].into_iter().zip(before) {
            // a record that cannot be read again is left out, as `_changed_files` leaves it
            if let Ok(after) = sha_of(memory)
                && after != before
            {
                files.push((memory.handle.clone(), before, after));
            }
        }
        let failure = result.as_ref().err();
        if let Some(failure) = failure
            && files.is_empty()
        {
            if failure.raised {
                return Err(raised(&failure.message));
            }
            self.lines
                .push(format!("refused\trow {}\t{}", row.number, failure.message));
            return Ok(());
        }
        self.seq += 1;
        let entry = Settling {
            seq: self.seq,
            date: self.request.today,
            decision: &row.decision,
            older: drop,
            newer: keep,
            reason: &row.reason,
            files,
            partial: failure.is_some(),
        };
        self.append(&line(&entry))?;
        if let Some(failure) = failure.filter(|failure| failure.raised) {
            return Err(raised(&failure.message));
        }
        self.touched.extend([row.a.clone(), row.b.clone()]);
        self.decided.insert(sorted_pair(&row.a, &row.b));
        self.lines.push(match result {
            Err(failure) => format!(
                "failed\trow {}\t{}; the records it changed are logged as settling {seq}: mem settle undo {seq} puts them back",
                row.number,
                failure.message,
                seq = self.seq
            ),
            Ok(text) => format!("applied\trow {}\tsettling {}: {text}", row.number, self.seq),
        });
        Ok(())
    }

    /// `_append_log`.
    pub(super) fn append(&self, text: &str) -> Result<(), Outcome> {
        let path = self.folder.join(LOG_NAME);
        safe_io::append_text(&path, text).map_err(|error| io_failure(&path, &error))
    }
}

/// The two handles in code point order.
pub(super) fn sorted_pair(a: &str, b: &str) -> (String, String) {
    let (first, second) = crate::session::settle::found::sides(a, b);
    (first.to_owned(), second.to_owned())
}
