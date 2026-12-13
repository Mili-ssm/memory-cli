//! `mem rules --unread` and `--read` (`commands/memory/listing.py::_rules_unread`, `_rules_read_targets`,
//! `_rules_read_only_refused`, `_rules_print_unread`, `_rules_mark_read`): list the short forms a model wrote that
//! nobody read, or mark them read.
//!
//! `--read` runs under the write lock, even when it only refuses; the decision is made once before it, so a
//! deferral leaves no lock file, and again under it.

use super::super::command::scope::{self, Scopes};
use super::super::command::{READ_ONLY_PROJECT, decided_then_locked, in_read_only_store, refuse};
use super::super::{
    Memory, Outcome, READ_ONLY_MEMORIES, Scope, defer_unported, done, log_before, update, writable,
};
use super::no_read_errors;
use crate::config::Env;
use crate::py;
use crate::usage;
use crate::yaml::Value;
use std::fmt::Write;
use std::path::Path;

/// What a call needs: the environment, the working folder, the store when it is a folder, the day and the options.
pub struct Call<'a> {
    pub env: &'a Env,
    /// `MEM_SANDBOX=1`: no links, parents or children.
    pub sandboxed: bool,
    pub cwd: &'a Path,
    pub store: Option<&'a Path>,
    pub today: &'a str,
    /// `--unread`.
    pub unread: bool,
    /// `--read HANDLE...` as typed; `["all"]` is every short form `--unread` lists.
    pub read: Option<&'a [&'a str]>,
}

/// `_flat`: the words of the text joined by single spaces.
fn flat(text: &str) -> String {
    text.split(py::is_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The memory of the pool a name asks for: the project's first, then the global one.
fn find<'a>(pool: &[&'a Memory], name: &str) -> Option<&'a Memory> {
    pool.iter().find(|m| m.handle == name).copied()
}

/// `_rules_read_targets`: the memories `--read` names. `Err` is Python's refusal, or a deferral.
fn targets(
    scopes: &Scopes<'_>,
    pool: &[&Memory],
    unread: &[&Memory],
    names: &[&str],
) -> Result<Vec<Memory>, Outcome> {
    if names == ["all"] {
        return Ok(unread.iter().map(|m| (*m).clone()).collect());
    }
    let mut found = Vec::new();
    for raw in names {
        let name = raw.strip_prefix("m:").unwrap_or(raw);
        let mine = pool
            .iter()
            .any(|m| m.scope == Scope::Project && m.handle == name);
        if !mine && let Some(refused) = scopes.parent_refusal(name)? {
            return Err(refused);
        }
        let Some(hit) = find(pool, name) else {
            return Err(refuse(&format!("no live memory named {raw}")));
        };
        found.push(hit.clone());
    }
    Ok(found)
}

/// `_rules_read_only_refused`: the refusal when a target sits in a store that cannot be written.
fn read_only(call: &Call<'_>, targets: &[Memory]) -> Option<Outcome> {
    targets.iter().find_map(|m| {
        let path = m.path.as_deref().unwrap_or(Path::new(""));
        in_read_only_store(call.store, &[path]).then(|| {
            let text = if m.scope == Scope::Project {
                READ_ONLY_PROJECT
            } else {
                READ_ONLY_MEMORIES
            };
            done(String::new(), format!("{text}\n"), 2)
        })
    })
}

/// The pool: the live memories of both scopes, the project's first.
fn decide(call: &Call<'_>) -> Result<Vec<Memory>, Outcome> {
    if call.unread && call.read.is_some() {
        return Err(refuse("--unread and --read cannot be used together."));
    }
    let scopes = scope::load(call.env, call.cwd, call.store, call.sandboxed)?;
    no_read_errors(&scopes.project)?;
    no_read_errors(&scopes.global)?;
    let pool: Vec<&Memory> = scopes
        .project
        .iter()
        .chain(&scopes.global)
        .filter(|m| m.is_live(call.today))
        .collect();
    let unread: Vec<&Memory> = pool
        .iter()
        .filter(|m| {
            m.short_by == Some("model") && m.short.as_deref().is_some_and(|s| !s.is_empty())
        })
        .copied()
        .collect();
    let Some(names) = call.read else {
        return Ok(unread.into_iter().cloned().collect());
    };
    let targets = targets(&scopes, &pool, &unread, names)?;
    if let Some(refused) = read_only(call, &targets) {
        return Err(refused);
    }
    for (at, memory) in targets.iter().enumerate() {
        if targets[..at]
            .iter()
            .any(|seen| seen.handle == memory.handle)
        {
            return defer_unported("a handle named twice for --read");
        }
        if memory.short_by.is_some() && writable(memory).is_err() {
            return defer_unported("a record whose YAML this port does not write back");
        }
    }
    Ok(targets)
}

/// `_rules_print_unread`.
fn listing(unread: &[Memory]) -> Outcome {
    let mut out = String::new();
    for m in unread {
        let _ = writeln!(
            out,
            "m:{}\t{}\t{}\n\tclaim: {}",
            m.handle,
            m.scope.name(),
            m.short.as_deref().unwrap_or(""),
            flat(&m.claim)
        );
    }
    if unread.is_empty() {
        out.push_str("No short form is waiting to be read.\n");
    }
    done(out, String::new(), 0)
}

/// `_rules_mark_read`: for each short form still marked, the log line and the write that drops the mark, in
/// Python's order; then its line.
fn mark_read(call: &Call<'_>, targets: &[Memory]) -> Outcome {
    let now = usage::utc_stamp(call.env);
    let mut out = String::new();
    for m in targets {
        if m.short_by.is_some() {
            let changes = [("short_by".to_owned(), None::<Value>)];
            let written = log_before(m, "edit", &now)
                .map_err(|error| error.message)
                .and_then(|()| {
                    update(m, call.today, &changes)
                        .map(drop)
                        .map_err(|error| error.to_string())
                });
            if let Err(message) = written {
                return done(out, format!("mem: {message}\n"), 1);
            }
        }
        let _ = writeln!(out, "m:{}\tread", m.handle);
    }
    done(out, String::new(), 0)
}

/// Runs `mem rules --unread` or `--read`: the text, or the reason Python must answer.
#[must_use]
pub fn rules_unread(call: &Call<'_>) -> Outcome {
    if call.read.is_none() {
        return decide(call).map_or_else(|outcome| outcome, |unread| listing(&unread));
    }
    decided_then_locked(
        call.env,
        || decide(call),
        |targets| mark_read(call, &targets),
    )
}
