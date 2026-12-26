//! What the native write commands (`confirm`, `remember`) share: the answer they give, the write lock they run
//! under, the read-only-store check, the project registry refresh and the usage line. The rule of each is the
//! same in Python for both commands; what differs (which paths are checked, which entry is logged) stays in the
//! command.

pub(super) mod act;
pub(super) mod end;
pub(super) mod exclude;
pub(super) mod lifetimes;
pub(super) mod scope;
pub(super) mod screen;

use super::lifetimes::STORE_MARKER;
use super::{Scope, Unsupported};
use crate::config::Env;
use crate::files::{os_message, resolve};
use crate::memories::locations::register;
use crate::platform::write_lock::{self, LockError};
use crate::usage::{self, Json};
use std::borrow::Cow;
use std::path::Path;

/// Why a call is handed to Python, so a metric can tell a behavior that is not ported from one deferred only to copy
/// Python's exact text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The behavior itself is not ported.
    Unported,
    /// The behavior is ported in substance; only Python's exact bytes (a message, a layout) are not reproduced.
    ByteExact,
    /// Not yet judged: the honest default.
    Unclassified,
}

impl Kind {
    /// The word `mem: hand-over (<word>)` prints.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Unported => "unported",
            Self::ByteExact => "byte-exact",
            Self::Unclassified => "unclassified",
        }
    }
}

/// A hand-over to Python: its [`Kind`] and, when known, the reason (empty when none was given).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deferral {
    pub kind: Kind,
    pub why: Cow<'static, str>,
}

impl Deferral {
    #[must_use]
    pub fn new(kind: Kind, why: impl Into<Cow<'static, str>>) -> Self {
        Self {
            kind,
            why: why.into(),
        }
    }

    /// A hand-over nobody has classified, with its reason.
    #[must_use]
    pub fn unclassified(why: impl Into<Cow<'static, str>>) -> Self {
        Self::new(Kind::Unclassified, why)
    }

    /// A hand-over with neither a kind nor a reason.
    #[must_use]
    pub const fn bare() -> Self {
        Self {
            kind: Kind::Unclassified,
            why: Cow::Borrowed(""),
        }
    }
}

/// What a write command printed, or why Python must run it.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing was written: Python answers.
    Defer(Deferral),
    Done {
        stdout: String,
        stderr: String,
        code: i32,
    },
}

impl Outcome {
    /// The unclassified hand-over for `why`.
    #[must_use]
    pub fn deferred(why: &str) -> Self {
        Self::Defer(Deferral::unclassified(why.to_owned()))
    }

    /// The hand-over for a behavior this port lacks.
    #[must_use]
    pub fn unported(why: &'static str) -> Self {
        Self::Defer(Deferral::new(Kind::Unported, why))
    }

    /// The hand-over made only to reproduce Python's exact bytes.
    #[must_use]
    pub fn byte_exact(why: &'static str) -> Self {
        Self::Defer(Deferral::new(Kind::ByteExact, why))
    }
}

/// # Errors
/// Always: the [`Outcome::Defer`] that hands the call to Python (unclassified).
pub fn defer<T>(why: &str) -> Result<T, Outcome> {
    Err(Outcome::deferred(why))
}

/// # Errors
/// Always: a hand-over because the behavior is not ported.
pub fn defer_unported<T>(why: &'static str) -> Result<T, Outcome> {
    Err(Outcome::Defer(Deferral::new(Kind::Unported, why)))
}

/// # Errors
/// Always: a hand-over for a location or link shape the resolver names (`shape` is its reason).
pub fn defer_shape<T>(shape: Unsupported) -> Result<T, Outcome> {
    Err(Outcome::Defer(Deferral::new(Kind::Unported, shape.0)))
}

/// # Errors
/// Always: a hand-over made only to reproduce Python's exact bytes.
pub fn defer_byte_exact<T>(why: &'static str) -> Result<T, Outcome> {
    Err(Outcome::Defer(Deferral::new(Kind::ByteExact, why)))
}

/// The store to write to, or the deferral when there is none or it lacks the marker.
///
/// # Errors
/// The [`Outcome::Defer`] for a missing or unmarked store.
pub fn writable_store(store: Option<&Path>) -> Result<&Path, Outcome> {
    match store {
        Some(root) if crate::config::is_store(root) => Ok(root),
        _ => Err(refuse("no writable store; run mem init.")),
    }
}

#[must_use]
pub fn done(stdout: String, stderr: String, code: i32) -> Outcome {
    Outcome::Done {
        stdout,
        stderr,
        code,
    }
}

/// Whether a write of a record of `scope` and `origin` asks the caller to check for a due settle run: a global one
/// not made by a pipeline, while the session start hook's flag is on. Whether a run is due, and its start, are the
/// caller's.
pub(super) fn asks_settle_check(env: &Env, scope: Scope, origin: Option<&str>) -> bool {
    scope == Scope::Global && origin != Some("pipeline") && env.get("MEM_SETTLE_AUTO") == Some("1")
}

/// The refusal for a location that cannot be resolved.
pub(super) fn cannot_resolve(why: &Unsupported) -> Outcome {
    refuse(&format!(
        "cannot resolve the project: {}; nothing was written.",
        why.0
    ))
}

/// The refusal for a record whose file cannot be rewritten without losing something.
pub(super) fn unwritable(memory: &super::Memory, why: &dyn std::fmt::Display) -> Outcome {
    let file = memory.path.as_deref().map_or_else(
        || format!("m:{}", memory.handle),
        |path| path.display().to_string(),
    );
    refuse(&format!(
        "{file} cannot be rewritten ({why}); repair the file. Nothing was written."
    ))
}

/// The answer of a command that refuses before it writes: `mem: <message>` on stderr, exit 2.
pub(super) fn refuse(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// The refusal of an option value the command line does not take: the option, the value and what it takes.
pub(super) fn bad_value(option: &str, value: &str, takes: &str) -> Outcome {
    refuse(&format!("{option}: '{value}' is not valid; give {takes}."))
}

/// The answer of a command whose project is linked to a folder the store lacks (`LinkUnreachableError`, printed by
/// `common.refusal_code`): the reason on stderr, exit 1, nothing written.
pub(super) fn refuse_unreachable(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 1)
}

/// Runs `decide` under the write lock; its `Err` is an answer as much as its `Ok`. Nothing is written when the
/// answer is [`Outcome::Defer`]. Callers settle every deferral before this; one reached here means another writer
/// changed the record in between, and the lock file it leaves is the one `mem-py` then takes anyway.
pub fn run_locked(env: &Env, decide: impl FnOnce() -> Result<Outcome, Outcome>) -> Outcome {
    match write_lock::held_in_state(env, None, || decide().unwrap_or_else(|outcome| outcome)) {
        Ok(outcome) => outcome,
        Err(LockError::Busy(busy)) => done(
            String::new(),
            format!("mem: {busy}\n"),
            write_lock::BUSY_EXIT,
        ),
        Err(LockError::Io(error)) => refuse(&format!(
            "the write lock cannot be taken ({}); nothing was written.",
            os_message(&error)
        )),
        Err(LockError::NoStateFolder) => refuse(write_lock::NO_STATE_FOLDER),
    }
}

/// The shape every locked command shares: `decide` once, so a deferral leaves no lock file, then again under the
/// write lock (another writer may have changed a record), then `apply` the decision.
pub(super) fn decided_then_locked<D>(
    env: &Env,
    decide: impl Fn() -> Result<D, Outcome>,
    apply: impl FnOnce(D) -> Outcome,
) -> Outcome {
    if let Err(Outcome::Defer(why)) = decide() {
        return Outcome::Defer(why);
    }
    run_locked(env, || decide().map(apply))
}

/// `date + days` as an ISO date; `None` past year 9999 (Python raises there).
pub(super) fn plus_days(today: &str, days: i64) -> Option<String> {
    let day: jiff::civil::Date = today.parse().ok()?;
    let end = day
        .checked_add(jiff::Span::new().try_days(days).ok()?)
        .ok()?;
    (end.year() <= 9999).then(|| end.to_string())
}

/// A date as `parser_args.date_arg` takes it: `YYYY-MM-DD` in ASCII digits, a real day of a year from 1. Python's
/// `date.fromisoformat` takes other forms too, but the pattern in front of it does not.
#[must_use]
pub(super) fn strict_date(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 10
        && bytes.iter().enumerate().all(|(at, b)| {
            if at == 4 || at == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i16>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let real = shaped
        && year >= 1
        && jiff::civil::Date::new(year, i8::try_from(month).ok()?, i8::try_from(day).ok()?).is_ok();
    real.then_some(text)
}

/// Whether the parser of Python takes `text` as a day (`date_arg`).
#[must_use]
pub fn date_parses(text: &str) -> bool {
    strict_date(text).is_some()
}

/// `inside(path, store)`: the path, symlinks resolved, is the store or lies in it.
fn inside(path: &Path, store: &Path) -> bool {
    resolve(path).starts_with(resolve(store))
}

/// Python's `_READ_ONLY_MEMORIES`: the refusal when the memories folder lies inside a read-only store.
pub const READ_ONLY_MEMORIES: &str =
    "mem: the memories folder is inside the store, which is read-only: it has no mem-store.yaml.";

/// Python's `_READ_ONLY_PROJECT`: the refusal when the project's memories lie inside a read-only store.
pub(super) const READ_ONLY_PROJECT: &str = "mem: this project is the store, which is read-only: it has no mem-store.yaml; a memory cannot be written here.";

/// The answer of a command that finds a memory of `scope` in a read-only store (`common._READ_ONLY_PROJECT` or
/// `_READ_ONLY_MEMORIES`): the refusal on stderr, exit 2, nothing written.
pub(super) fn read_only_refusal(scope: Scope) -> Outcome {
    let text = match scope {
        Scope::Project => READ_ONLY_PROJECT,
        Scope::Global => READ_ONLY_MEMORIES,
    };
    done(String::new(), format!("{text}\n"), 2)
}

/// The store is not writable (it has no marker file) and one of `paths` is in it.
#[must_use]
pub fn in_read_only_store(store: Option<&Path>, paths: &[&Path]) -> bool {
    store.is_some_and(|store| {
        !store.join(STORE_MARKER).is_file() && paths.iter().any(|path| inside(path, store))
    })
}

/// The registry change a command makes for the project `root`, planned before any write; `None` also for a registry
/// that cannot be written back, which Python's `register_project` passes over.
pub(super) fn plan_registry(env: &Env, root: &Path, today: &str) -> Option<register::Planned> {
    register::plan(env, root, today).unwrap_or(None)
}

/// The registry write after the command: planned again, as a fresh read, and written when it changes anything.
/// A failure never changes what the command prints.
pub(super) fn refresh_registry(env: &Env, root: &Path, today: &str) {
    if let Ok(Some(planned)) = register::plan(env, root, today)
        && planned.changes()
    {
        let _ = register::write(&planned);
    }
}

/// The usage line of a command that finished; `entry` is what the command adds to the stamp.
pub(super) fn log_usage_line(store: Option<&Path>, entry: &[(&str, Json)], env: &Env, cwd: &Path) {
    usage::log_usage(store, entry, env, &usage::utc_stamp(env), Some(cwd));
}

#[cfg(test)]
mod tests;
