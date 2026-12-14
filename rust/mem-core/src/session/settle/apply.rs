//! `mem settle apply --verdicts F`
//! (`commands/memory/settle.py::_settle_apply`, `settle/verdicts.py::apply_verdicts`).
//!
//! Python reads the file, takes `.settle-lock`, then the store write lock, loads the state and the memories, judges
//! each row (the refusals, then `nothing` or the action, whose writes are the records, the `.curation-log` and one
//! `.settle-log` line) and finally logs the pairs left and writes the state. The port does the same in the same
//! order, a row at a time, so a row sees what the rows before it changed.
//!
//! Everything it cannot do as Python does is [`Outcome::Defer`], and it is decided from a read before the first
//! lock file: a file it reads differently, a row whose merge, supersede or distinct it does not write exactly, a reason
//! it does not clear, a state or log of a shape it does not read. Python reads the memories under the locks, so the same read
//! is made again there, before the first write; what it finds that the port cannot do is a deferral that leaves
//! only the lock file, which Python takes too. A missing state is the first use: written first, then the answer
//! (every row refused, no listing is recorded). No usage line: Python writes none.

mod finish;
mod log;
mod rows;
mod run;
mod verdicts;

use super::first_use::{self, Init};
use super::found::{Found, pending};
use super::state::{Json, State, Stored, read_state};
use super::{Request, lock, read_log};
use crate::memories::{
    Memory, Outcome, Scope, defer_unported, done, global_lifetimes_native, load_memories,
    run_locked, screen_refusing,
};
use crate::py::json::value::PyValue;
use rows::Judge;
use run::{Run, sorted_pair};
use std::collections::HashSet;
use std::path::Path;
use verdicts::Read;

/// What the file asks of the command.
enum Work<'r> {
    /// The file holds no list: one refused line.
    NotAList,
    /// No listing is recorded: every row is refused and nothing changes. The number of rows.
    NoListing(usize),
    Rows(&'r [PyValue]),
}

/// Everything the command reads before its first write.
struct Loaded<'r> {
    memories: Vec<Memory>,
    state: State,
    /// The first use to write before anything else, when there was no state.
    init: Option<Init>,
    seq: i64,
    work: Work<'r>,
}

/// Runs the command in the memories `folder` for the verdicts file `path`.
pub(super) fn run(folder: &Path, request: &Request, path: &str) -> Result<Outcome, Outcome> {
    let rows = match verdicts::read(path)? {
        Read::Unreadable(outcome) => return Ok(outcome),
        Read::Rows(rows) => rows,
    };
    // a refusal is answered under the locks, which Python takes first; only a hand-over is decided here
    if let Err(deferral @ Outcome::Defer(_)) = load(folder, request, &rows) {
        return Err(deferral);
    }
    lock::held(folder, || {
        Ok(run_locked(request.env, || {
            under_lock(folder, request, &rows)
        }))
    })
}

/// What Python does with both locks held: read again, judge and write, print.
///
/// Invariant: no deferral follows a write. [`load`] judges every row with nothing touched before the first row
/// writes, and a deferral comes only from a row that reaches a check past its refusals (a decision, a reason scan,
/// a merge the port does not write), judged against records that do not change between rows. A row of the real
/// pass is judged with the handles earlier rows touched, which only adds refusals before those checks, so it
/// reaches a subset of what the pre-pass reached and cannot defer. The one scan the pre-pass does not run is the
/// making of the list of terms; it happens at the first row that scans, before any merge has written.
fn under_lock(folder: &Path, request: &Request, rows: &PyValue) -> Result<Outcome, Outcome> {
    let loaded = load(folder, request, rows)?;
    if let Some(init) = &loaded.init {
        init.write(folder)?;
    }
    let rows = match loaded.work {
        Work::NotAList => {
            let text = "refused\tthe file must hold a list of verdicts\n";
            return Ok(done(text.to_owned(), String::new(), 0));
        }
        Work::NoListing(count) => return Ok(no_listing(count)),
        Work::Rows(rows) => rows,
    };
    let judged = loaded
        .state
        .judged()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let listing = listing(&loaded.memories, &loaded.state, request);
    let listed: HashSet<_> = listing
        .iter()
        .map(|pair| sorted_pair(&pair.a, &pair.b))
        .collect();
    let judge = Judge::new(&loaded.memories, &listing, judged, request.store);
    let mut run = Run::new(folder, request, judge, loaded.seq);
    for (at, raw) in rows.iter().enumerate() {
        if let Err(outcome) = run.row(at + 1, raw) {
            return Ok(after_printed(&run.stderr, outcome));
        }
    }
    if let Err(outcome) = run.finish(loaded.state, &listed, request.now) {
        return Ok(after_printed(&run.stderr, outcome));
    }
    Ok(done(lines(&run.lines), run.stderr, 0))
}

/// A command that ends after some rows: Python already printed each barred row's scan message on stderr during
/// the loop, so it comes before the error that ended the run.
fn after_printed(printed: &str, outcome: Outcome) -> Outcome {
    match outcome {
        Outcome::Done {
            stdout,
            stderr,
            code,
        } => Outcome::Done {
            stdout,
            stderr: format!("{printed}{stderr}"),
            code,
        },
        deferral @ Outcome::Defer(_) => deferral,
    }
}

/// `print("\n".join(lines))`.
fn lines(lines: &[String]) -> String {
    lines.join("\n") + "\n"
}

/// `NoListing`: a refusal per row on stdout, then the message on stderr.
fn no_listing(count: usize) -> Outcome {
    let why = "no listing is recorded: run `mem settle pending` first";
    let refused: Vec<String> = (1..=count)
        .map(|number| format!("refused\trow {number}\t{why}"))
        .collect();
    let stdout = if refused.is_empty() {
        format!("refused\t{why}\n")
    } else {
        lines(&refused)
    };
    done(
        stdout,
        "mem: run `mem settle pending` first: nothing was changed\n".to_owned(),
        1,
    )
}

/// `_pair_keys`' source: the pairs `pending` lists now.
fn listing(memories: &[Memory], state: &State, request: &Request) -> Vec<Found> {
    let judged: HashSet<&str> = state.judged().into_iter().collect();
    pending(memories, &judged, request.today)
}

/// The reads, and every decision to defer, made without a write.
fn load<'r>(folder: &Path, request: &Request, rows: &'r PyValue) -> Result<Loaded<'r>, Outcome> {
    if !global_lifetimes_native(request.env, request.store) {
        return defer_unported("lifetimes settings Python prints problems of");
    }
    let memories = load_memories(folder, Scope::Global);
    let (state, init) = match read_state(folder)? {
        Stored::Existing(state) => (state, None),
        Stored::FirstUse => {
            let init = first_use::plan(folder, &memories)?;
            (init.state.clone(), Some(init))
        }
    };
    let PyValue::List(rows) = rows else {
        return Ok(Loaded {
            memories,
            state,
            init,
            seq: 0,
            work: Work::NotAList,
        });
    };
    if !matches!(state.get("offered_pairs"), Some(Json::List(_))) {
        return Ok(Loaded {
            memories,
            state,
            init,
            seq: 0,
            work: Work::NoListing(rows.len()),
        });
    }
    finish::check(&state)?;
    let seq = last_seq(folder)?;
    let judged = state.judged().into_iter().map(str::to_owned).collect();
    let listing = listing(&memories, &state, request);
    let judge = Judge::new(&memories, &listing, judged, request.store);
    let none = HashSet::new();
    for (at, raw) in rows.iter().enumerate() {
        judge.judge(at + 1, raw, &none, &mut |reason| scanned(request, reason))?;
    }
    Ok(Loaded {
        memories,
        state,
        init,
        seq,
        work: Work::Rows(rows),
    })
}

/// The scan of a reason without the list of terms Python makes: what the scans refuse is answered by the run.
fn scanned(request: &Request, reason: &str) -> Result<Option<String>, Outcome> {
    match screen_refusing(request.env, (&[reason], &[reason]), "lesson", true, false) {
        Ok(_) => Ok(None),
        Err(Outcome::Done { stderr, .. }) => Ok(Some(stderr)),
        Err(other) => Err(other),
    }
}

/// The highest `seq` of the log, 0 when there is none (`max(..., default=0)`: a log of negative numbers only gives
/// the highest of them).
fn last_seq(folder: &Path) -> Result<i64, Outcome> {
    let mut top: Option<i64> = None;
    for entry in read_log(folder)? {
        if matches!(entry.get("seq"), Some(PyValue::Bool(_))) {
            return defer_unported("a settling numbered by a truth value");
        }
        match super::integer(entry.get("seq")).map(i64::try_from) {
            Some(Ok(seq)) => top = top.max(Some(seq)),
            Some(Err(_)) => return defer_unported("a settling number past 64 bits"),
            None => {}
        }
    }
    Ok(top.unwrap_or(0))
}

#[cfg(test)]
mod tests;
