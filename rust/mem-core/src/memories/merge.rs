//! `mem merge` (`commands/memory/pairs.py::cmd_merge`, `_two`, `_merge_pair`, `shared.py::_act`): fold one memory
//! into another of the same scope: the kept one counts both observations, takes the other's body under a dated
//! heading and merges the logs and versions; the other is marked superseded by it.
//!
//! Native when both handles are in the scope the call names (the project's, or the global one with `--global`),
//! neither record comes from a session (a merge then renews the standing of the sources) and the claims need no
//! `--force` or the flag is given. Everything else (a handle in another scope, a parent or child holding it,
//! the same handle twice, a record the port cannot write back) goes to Python before any write. The pair is
//! decided as `command::act` decides one memory, but the writes touch two records, so the driver is here.

use super::command::act::{Call, refusal};
use super::command::lifetimes::load_for;
use super::command::scope::{self, held};
use super::command::{
    Outcome, defer, done, in_read_only_store, log_usage_line, refresh_registry, run_locked,
};
use super::mark::with_note;
use super::matching::flagged_words;
use super::sightings::{merged_log, merged_versions};
use super::{Memory, Scope, UpdateError, log_before, update, writable};
use crate::config::Env;
use crate::files::io_error;
use crate::memories::locations::register;
use crate::py::{PyError, strip};
use crate::usage::{self, Json};
use crate::yaml::Value;
use std::path::{Path, PathBuf};

/// Both records and the registry change, decided and not written.
struct Decision {
    keep: Memory,
    drop: Memory,
    observed: u64,
    registry: Option<register::Planned>,
    root: Option<PathBuf>,
}

fn name(handle: &str) -> &str {
    handle.strip_prefix("m:").unwrap_or(handle)
}

fn count(memory: &Memory) -> Result<u64, Outcome> {
    memory
        .observed
        .parse()
        .or_else(|_| defer("an observed count that is not a number"))
}

/// Both records are readable and outside a read-only store.
fn writable_records(store: Option<&Path>, both: [&Memory; 2]) -> Result<(), Outcome> {
    for memory in both {
        let path = memory.path.as_deref().unwrap_or(Path::new(""));
        if memory.error.is_some() {
            return defer("an unreadable record");
        }
        if in_read_only_store(store, &[path]) {
            return defer("a record in a read-only store");
        }
    }
    Ok(())
}

fn no_session(both: [&Memory; 2]) -> Result<(), Outcome> {
    if both
        .iter()
        .any(|memory| memory.origin == Some("transcript"))
    {
        return defer("a record from a session: the merge renews its standing");
    }
    Ok(())
}

/// The sum of both counts, when this port can write both records back.
fn rewritable(keep: &Memory, drop: &Memory) -> Result<u64, Outcome> {
    if [keep, drop].iter().any(|memory| writable(memory).is_err()) {
        return defer("a record whose YAML this port does not write back");
    }
    count(keep)?
        .checked_add(count(drop)?)
        .map_or_else(|| defer("an observed count too large"), Ok)
}

/// Whether `_merge_pair` of these two records is one this port writes, decided before any lock: the observed
/// count the merge will write, or the deferral. `settle apply` merges through this, with no scope or `--force`.
///
/// # Errors
/// [`Outcome::Defer`] for a record the port cannot write back exactly.
pub fn pair_deferral(store: Option<&Path>, keep: &Memory, drop: &Memory) -> Result<u64, Outcome> {
    writable_records(store, [keep, drop])?;
    no_session([keep, drop])?;
    rewritable(keep, drop)
}

/// Whether the global lifetimes (`lifetimes_for(args, "global")`) load without a problem Python would print.
#[must_use]
pub fn global_lifetimes_native(env: &Env, store: Option<&Path>) -> bool {
    load_for(env, store, None, Scope::Global).is_some()
}

/// Everything `cmd_merge` decides before its first write; `Err` is a deferral, or the refusal Python gives.
fn decide(call: &Call, drop: &str, force: bool) -> Result<Decision, Outcome> {
    if name(call.handle) == name(drop) {
        return defer("the same memory twice: Python words the refusal");
    }
    let scopes = scope::load(call.env, call.cwd, call.store)?;
    let list = if call.is_global {
        &scopes.global
    } else {
        &scopes.project
    };
    let (Some(keep), Some(drop)) = (held(list, name(call.handle)), held(list, name(drop))) else {
        return defer("a handle that is not in the scope the call names");
    };
    let both = [keep, drop];
    writable_records(call.store, both)?;
    if let Some(refused) = both.iter().find_map(|memory| scope::moved(memory)) {
        return Err(refused);
    }
    no_session(both)?;
    let flagged = flagged_words(&keep.claim, &drop.claim);
    if !flagged.is_empty() && !force {
        return Err(refusal(
            "",
            &format!(
                "these claims differ in {}: they may be opposites or different versions; use --force to merge anyway.",
                flagged.join(", ")
            ),
        ));
    }
    let observed = rewritable(keep, drop)?;
    let root = scopes.root.clone();
    let registry = scope::registry(call.env, root.as_deref(), keep.scope, call.today)?;
    Ok(Decision {
        keep: keep.clone(),
        drop: drop.clone(),
        observed,
        registry,
        root,
    })
}

/// `_merge_pair`'s changes to the kept record, in Python's key order.
fn kept_changes(
    keep: &Memory,
    drop: &Memory,
    observed: u64,
    today: &str,
) -> Vec<(String, Option<Value>)> {
    let mut changes = vec![(
        "observed".to_owned(),
        Some(Value::Int(observed.to_string())),
    )];
    if !strip(&drop.body).is_empty() {
        let heading = format!("Merged from m:{} on {today}:", drop.handle);
        changes.push((
            "body".to_owned(),
            Some(Value::Str(with_note(&keep.body, &heading, &drop.body))),
        ));
    }
    let list =
        |entries: Vec<String>| Some(Value::List(entries.into_iter().map(Value::Str).collect()));
    let log = merged_log(keep, drop);
    if log != keep.log {
        changes.push(("log".to_owned(), list(log)));
    }
    let versions = merged_versions(keep, drop, today);
    if !versions.is_empty() && versions != keep.versions {
        changes.push(("versions".to_owned(), list(versions)));
    }
    changes
}

/// Why [`merge_pair`] stopped after the writes that came before it.
pub struct MergeFailure {
    /// The text Python prints for the exception.
    pub message: String,
    /// Python raises an exception that is neither `OSError` nor `ValueError`, which `settle apply` does not turn
    /// into a failed row: it logs what changed and stops (`verdicts._is_fatal`), or this port writes less than
    /// Python does ([`UpdateError::OnlyPython`]). Both need a record that changed after it was read, under the
    /// lock: the reads that decide native or Python ([`pair_deferral`]) parse the same files.
    pub raised: bool,
}

/// Whether Python's exception of this class is an `OSError` or a `ValueError` (`UnicodeDecodeError` is one).
fn is_row_failure(name: &str) -> bool {
    matches!(
        name,
        "ValueError" | "UnicodeDecodeError" | "OSError" | "FileNotFoundError" | "PermissionError"
    )
}

fn of_py(error: &PyError) -> MergeFailure {
    MergeFailure {
        message: error.message.clone(),
        raised: !is_row_failure(error.name),
    }
}

/// Python's text of the `OSError` a failed replace raises (`[Errno 36] File name too long: '<temporary file>'`),
/// rebuilt from the error `tempfile` wraps (`<strerror> (os error N) at path "<temporary file>"`); the text as it
/// is when it has no such shape.
fn oserror_text(error: &std::io::Error) -> String {
    let text = error.to_string();
    let errno = text
        .split_once("(os error ")
        .and_then(|(_, rest)| rest.split_once(')'))
        .and_then(|(number, _)| number.parse::<i32>().ok());
    let path = text
        .split_once(" at path \"")
        .and_then(|(_, rest)| rest.strip_suffix('"'));
    match (errno, path) {
        // `tempfile` prints the path with `{:?}`, which escapes `\` and `"` (every `\` of a Windows path).
        (Some(errno), Some(path)) => {
            let path = path.replace("\\\\", "\\").replace("\\\"", "\"");
            io_error(Path::new(&path), &std::io::Error::from_raw_os_error(errno)).message
        }
        _ => text,
    }
}

fn of_update(error: &UpdateError) -> MergeFailure {
    MergeFailure {
        message: match error {
            UpdateError::Io(error) => oserror_text(error),
            other => other.to_string(),
        },
        raised: match error {
            UpdateError::Python(error) => !is_row_failure(error.name),
            UpdateError::Io(_) => false,
            UpdateError::OnlyPython(_) => true,
        },
    }
}

/// `_merge_pair`'s writes, in Python's order: both log lines, the mark on the dropped record, the kept record.
/// `observed` is the sum [`pair_deferral`] gave; `now` is the stamp `usage::utc_stamp` gives. The line it prints.
///
/// What Python's merge can raise: `OSError` and `ValueError` (reads, writes, a decode error, a frontmatter that
/// is no mapping), `yaml.YAMLError` (not a `ValueError`) and nothing else this port reaches.
///
/// # Errors
/// The failure, after the writes that came before it.
pub fn merge_pair(
    keep: &Memory,
    drop: &Memory,
    observed: u64,
    (today, now): (&str, &str),
) -> Result<String, MergeFailure> {
    let changes = kept_changes(keep, drop, observed, today);
    let drop_changes = [
        (
            "status".to_owned(),
            Some(Value::Str("superseded".to_owned())),
        ),
        (
            "superseded_by".to_owned(),
            Some(Value::Str(keep.handle.clone())),
        ),
    ];
    log_before(keep, "merge", now)
        .and_then(|()| log_before(drop, "merge", now))
        .map_err(|error| of_py(&error))?;
    update(drop, today, &drop_changes)
        .and_then(|_| update(keep, today, &changes))
        .map_err(|error| of_update(&error))?;
    Ok(format!(
        "m:{}\tobserved {observed}, merged m:{}",
        keep.handle, drop.handle
    ))
}

/// The writes of `mem merge`, then the registry and the usage line.
fn apply(call: &Call, decision: &Decision) -> Outcome {
    let (keep, drop) = (&decision.keep, &decision.drop);
    let now = usage::utc_stamp(call.env);
    let line = match merge_pair(keep, drop, decision.observed, (call.today, now.as_str())) {
        Ok(line) => line,
        Err(failure) => return refusal("", &failure.message),
    };
    if let (Some(root), true) = (&decision.root, decision.registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let entry = [
        ("cmd", Json::Str("merge".to_owned())),
        ("scope", Json::Str(keep.scope.name().to_owned())),
    ];
    log_usage_line(call.store, &entry, call.env, call.cwd);
    done(format!("{line}\n"), String::new(), 0)
}

/// `mem merge KEEP DROP [--force]`. Nothing is written, and no lock is taken, when the answer is
/// [`Outcome::Defer`].
#[must_use]
pub fn merge(call: &Call, drop: &str, force: bool) -> Outcome {
    if let Err(Outcome::Defer(why)) = decide(call, drop, force) {
        return Outcome::Defer(why);
    }
    run_locked(call.env, || {
        decide(call, drop, force).map(|decision| apply(call, &decision))
    })
}

#[cfg(test)]
mod tests {
    use super::{UpdateError, is_row_failure, of_py, of_update};
    use crate::py::PyError;

    /// `tempfile`'s `{:?}` escapes are undone before `repr` quotes the path once, as Python does (errno 36 is ENAMETOOLONG on Linux only).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tempfile_error_reads_as_python_words_it() {
        use super::oserror_text;
        let error = std::io::Error::other(r#"File name too long (os error 36) at path "a\\b\"c""#);
        assert_eq!(
            oserror_text(&error),
            r#"[Errno 36] File name too long: 'a\\b"c'"#
        );
    }

    #[test]
    fn only_oserror_and_valueerror_make_a_row_failure() {
        for name in [
            "ValueError",
            "UnicodeDecodeError",
            "OSError",
            "FileNotFoundError",
            "PermissionError",
        ] {
            assert!(is_row_failure(name), "{name}");
        }
        assert!(!is_row_failure("YAMLError"));
        assert!(of_py(&PyError::new("YAMLError", "x")).raised);
        assert!(!of_py(&PyError::value("x")).raised);
        let io = UpdateError::Io(std::io::Error::other("x"));
        assert!(!of_update(&io).raised);
        assert!(of_update(&UpdateError::Python(PyError::new("YAMLError", "x"))).raised);
        assert!(of_update(&UpdateError::OnlyPython("x".to_owned())).raised);
    }
}
