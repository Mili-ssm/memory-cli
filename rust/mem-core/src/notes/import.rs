//! `mem import SOURCE [--dry-run] [--overwrite] [--with-sources] [--research-data]` (`commands/sources.py`
//! `cmd_import`): copies the notes of another folder into the store; the source is never changed.
//!
//! Python's order is kept: the source (a folder, apart from the store), the lock of `.import-recovery` for a real
//! run, the pending journal, the plan, the flagged files, then the effects: the journal of everything about to be
//! written, the files in order (copies, curation log, topics), the index, the journal cleared. The decisions that
//! hand the call over (a source or store shape this port does not judge, a scratch copy of the store it cannot
//! judge) are made from a read before the lock, and again under it; the writes only start after both.
//!
//! `journal.json` follows `platform::file_journal` (same keys, not the same bytes as Python's).
//!
//! Handed over, among others: a source that starts with `~` or is empty, a topics entry that is not plain words,
//! a store or source this port cannot copy or read as Python does, a failure while writing (the journal is rolled
//! back first, so the store is as it was).
//!
//! `import-recover` is [`recover::recover_import`].

mod list;
mod plan;
mod recover;
mod topics;
mod write;

use crate::config::Env;
use crate::files;
use crate::memories::{Outcome, defer_unported, done};
use crate::notes::{Problem, apply_index, check};
use crate::platform::file_journal::FileJournal;
use crate::py::PyError;
use crate::usage::{self, Json};
use plan::{Plan, flagged, plan};
use std::fmt::Write;
use std::path::{Path, PathBuf};

pub use recover::recover_import;

const JOURNAL_FOLDER: &str = ".import-recovery";
const BUSY: &str = "another import or recovery is running";

/// What the call asks.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the four flags of `mem import`, as argparse reads them"
)]
pub struct Request<'a> {
    pub env: &'a Env,
    /// The store, resolved.
    pub store: &'a Path,
    /// `SOURCE` as given.
    pub source: &'a str,
    pub dry_run: bool,
    pub overwrite: bool,
    pub with_sources: bool,
    pub research_data: bool,
    pub cwd: Option<&'a Path>,
    /// Where a dry run makes its scratch copy of the store (`tempfile.gettempdir()`).
    pub scratch_parent: &'a Path,
    /// A fresh 32-character lowercase hexadecimal group id; `None` when the caller has no randomness.
    pub new_group: &'a dyn Fn() -> Option<String>,
}

fn refused(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

fn failed(message: &str) -> Outcome {
    refused(&format!("import failed: {message}"))
}

/// `Path(text).is_dir()` and `.resolve()`, or the refusal; a text this port cannot word is handed over.
fn source_folder(call: &Request) -> Result<PathBuf, Outcome> {
    if call.source.is_empty() || call.source.starts_with('~') {
        return defer_unported("a source that is empty or names a home folder");
    }
    let given = Path::new(call.source);
    if !given.is_dir() {
        let Some(shown) = files::path_text(given) else {
            return defer_unported("a source path Python words differently");
        };
        return Err(refused(&format!("the source is not a folder: {shown}")));
    }
    let src = files::resolve(given);
    let inside = |inner: &Path, outer: &Path| {
        if cfg!(windows) {
            let low = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
            low(inner).starts_with(low(outer))
        } else {
            inner.starts_with(outer)
        }
    };
    if inside(&src, call.store) || inside(call.store, &src) {
        return Err(refused(
            "the source and the store must be separate folders, neither inside the other.",
        ));
    }
    Ok(src)
}

/// Everything decided before an effect: the plan, the flagged files, the problems a dry run reports.
struct Ready {
    plan: Plan,
    flagged: Vec<String>,
    problems: Vec<Problem>,
}

/// The reads of `_run_import` up to the effects. `Done` is a refusal Python words, `Defer` a hand-over.
fn prepare(call: &Request, src: &Path, journal: &FileJournal) -> Result<Ready, Outcome> {
    match journal.pending() {
        Err(_) => return defer_unported("a journal path Python refuses"),
        Ok(true) => {
            return Err(failed(
                "an import was interrupted. Run mem import-recover before retrying",
            ));
        }
        Ok(false) => {}
    }
    let union = topics::union(src, call.store)?;
    let options = list::Options {
        with_sources: call.with_sources,
        research_data: call.research_data,
    };
    let plan = plan((src, call.store), (&options, call.overwrite), union)?;
    let flagged = flagged(src, &plan.files, call.env)?;
    let problems = write::scratch_problems(&plan, call.scratch_parent)?;
    Ok(Ready {
        plan,
        flagged,
        problems,
    })
}

fn counted(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// `_import_report`.
fn report(plan: &Plan, problems: &[Problem], flagged: &[String]) -> Result<String, Outcome> {
    let (Some(src), Some(dest)) = (files::path_text(&plan.src), files::path_text(&plan.dest))
    else {
        return defer_unported("a path Python words differently");
    };
    let [literature, knowledge, research] = plan.kinds;
    let mut out = String::new();
    let _ = write!(
        out,
        "source: {src}\ndestination: {dest}\nnotes: {literature} literature, {knowledge} knowledge, {research} research\n\
         files: {} copied, {} identical, {} conflicts\ntopics: {} added, {} kept as they were\n\
         check: {}\nflagged: {}\n",
        plan.todo.len(),
        plan.same.len(),
        plan.conflicts.len(),
        plan.topics.added.len(),
        plan.topics.kept.len(),
        counted(problems.len(), "problem"),
        counted(flagged.len(), "file"),
    );
    let mut skipped = plan.skipped.clone();
    skipped.sort();
    let shown: Vec<String> = problems.iter().take(20).map(ToString::to_string).collect();
    for (header, items) in [
        ("skipped symlinks:", &skipped),
        ("conflicts:", &plan.conflicts),
        ("topics kept:", &plan.topics.kept),
        ("check problems (first 20):", &shown),
        ("flagged:", &flagged.to_vec()),
    ] {
        if !items.is_empty() {
            let _ = writeln!(out, "{header}");
            for item in items {
                let _ = writeln!(out, "  {item}");
            }
        }
    }
    Ok(out)
}

fn log_import(call: &Request, plan: &Plan) {
    let int = |n: usize| Json::Int(i64::try_from(n).unwrap_or(i64::MAX));
    usage::log_usage(
        Some(call.store),
        &[
            ("cmd", Json::Str("import".to_owned())),
            ("copied", int(plan.todo.len())),
            ("conflicts", int(plan.conflicts.len())),
        ],
        call.env,
        &usage::utc_stamp(call.env),
        call.cwd,
    );
}

/// The answer of a call whose effects are done: the usage line, then the report.
fn answered(call: &Request, plan: &Plan, text: String) -> Outcome {
    log_import(call, plan);
    done(text, String::new(), 0)
}

fn finish(call: &Request, plan: &Plan, problems: &[Problem], flagged: &[String]) -> Outcome {
    match report(plan, problems, flagged) {
        Ok(text) => answered(call, plan, text),
        Err(outcome) => outcome,
    }
}

/// A real run under the lock: the journal, the files, the index, the check and the report text, and only then
/// the journal cleared. Every hand-over after the first write rolls the files back first, so Python never runs
/// the import again over notes already imported. The index files are not journaled (as in Python: they are
/// derived from the notes); whether the store can be indexed and checked is decided on the scratch copy before the
/// first write, and a rollback rebuilds them from the restored notes, as `import-recover` does.
fn apply(call: &Request, ready: &Ready, journal: &FileJournal) -> Outcome {
    let group = call.new_group;
    let planned = match write::payloads(&ready.plan, call.store, Some(group)) {
        Ok(planned) => planned,
        Err(outcome) => return outcome,
    };
    let rolled_back = |outcome: Outcome| {
        if journal.rollback().is_ok() && journal.clear().is_ok() {
            let _ = apply_index(call.store);
        }
        outcome
    };
    if !planned.is_empty() {
        let published = write::changes(journal, &planned).and_then(|changes| {
            journal
                .publish(&changes)
                .or_else(|_| defer_unported("a journal this port cannot publish"))
        });
        if let Err(outcome) = published {
            return outcome;
        }
    }
    if write::write_all(call.store, &planned).is_err() {
        return rolled_back(Outcome::unported("a write that failed"));
    }
    if apply_index(call.store).is_err() {
        return rolled_back(Outcome::unported("an index this port cannot rebuild"));
    }
    let Ok(problems) = check(call.store) else {
        return rolled_back(Outcome::unported(
            "a store this port does not judge once the notes are imported",
        ));
    };
    let text = match report(&ready.plan, &problems, &ready.flagged) {
        Ok(text) => text,
        Err(outcome) => return rolled_back(outcome),
    };
    if !planned.is_empty() && journal.clear().is_err() {
        return Outcome::unported("a journal this port cannot clear");
    }
    answered(call, &ready.plan, text)
}

/// Runs `mem import`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn import_notes(call: &Request) -> Outcome {
    let src = match source_folder(call) {
        Ok(src) => src,
        Err(outcome) => return outcome,
    };
    let Ok(journal) = FileJournal::new(call.store, JOURNAL_FOLDER, 1) else {
        return Outcome::unported("a journal Python refuses");
    };
    if call.dry_run {
        return match prepare(call, &src, &journal) {
            Ok(ready) => finish(call, &ready.plan, &ready.problems, &ready.flagged),
            Err(outcome) => outcome,
        };
    }
    // the decision before the lock; a refusal waits for the lock, which Python takes first
    if let Err(Outcome::Defer(why)) = prepare(call, &src, &journal) {
        return Outcome::Defer(why);
    }
    let answer: Result<Outcome, PyError> = journal.locked(|| match prepare(call, &src, &journal) {
        Ok(ready) => apply(call, &ready, &journal),
        Err(outcome) => outcome,
    });
    match answer {
        Ok(outcome) => outcome,
        Err(error) if error.message == BUSY => failed(BUSY),
        Err(_) => Outcome::unported("a lock Python words itself"),
    }
}

#[cfg(all(test, unix))]
mod tests;
