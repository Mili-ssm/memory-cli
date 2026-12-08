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
use super::command::scope::{self, held};
use super::command::{
    Outcome, defer, done, in_read_only_store, log_usage_line, refresh_registry, run_locked,
};
use super::mark::with_note;
use super::matching::flagged_words;
use super::sightings::{merged_log, merged_versions};
use super::{Memory, log_before, update, writable};
use crate::memories::locations::register;
use crate::py::strip;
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
    for memory in both {
        let path = memory.path.as_deref().unwrap_or(Path::new(""));
        if memory.error.is_some() {
            return defer("an unreadable record");
        }
        if in_read_only_store(call.store, &[path]) {
            return defer("a record in a read-only store");
        }
    }
    if let Some(refused) = both.iter().find_map(|memory| scope::moved(memory)) {
        return Err(refused);
    }
    if both
        .iter()
        .any(|memory| memory.origin == Some("transcript"))
    {
        return defer("a record from a session: the merge renews its standing");
    }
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
    if both.iter().any(|memory| writable(memory).is_err()) {
        return defer("a record whose YAML this port does not write back");
    }
    let observed = count(keep)?
        .checked_add(count(drop)?)
        .map_or_else(|| defer("an observed count too large"), Ok)?;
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
fn kept_changes(decision: &Decision, today: &str) -> Vec<(String, Option<Value>)> {
    let (keep, drop) = (&decision.keep, &decision.drop);
    let mut changes = vec![(
        "observed".to_owned(),
        Some(Value::Int(decision.observed.to_string())),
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

/// The writes, in Python's order: both log lines, the mark on the dropped record, the kept record.
fn apply(call: &Call, decision: &Decision) -> Outcome {
    let (keep, drop) = (&decision.keep, &decision.drop);
    let now = usage::utc_stamp(call.env);
    let changes = kept_changes(decision, call.today);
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
    let written = log_before(keep, "merge", &now)
        .and_then(|()| log_before(drop, "merge", &now))
        .map_err(|error| error.message)
        .and_then(|()| {
            update(drop, call.today, &drop_changes)
                .and_then(|_| update(keep, call.today, &changes))
                .map_err(|error| error.to_string())
        });
    if let Err(message) = written {
        return refusal("", &message);
    }
    if let (Some(root), true) = (&decision.root, decision.registry.is_some()) {
        refresh_registry(call.env, root, call.today);
    }
    let entry = [
        ("cmd", Json::Str("merge".to_owned())),
        ("scope", Json::Str(keep.scope.name().to_owned())),
    ];
    log_usage_line(call.store, &entry, call.env, call.cwd);
    done(
        format!(
            "m:{}\tobserved {}, merged m:{}\n",
            keep.handle, decision.observed, drop.handle
        ),
        String::new(),
        0,
    )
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
