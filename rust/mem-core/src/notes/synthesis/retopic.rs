//! `mem synthesis topics s:HANDLE TOPICS` (`commands/synthesis.py` `_structure_topics_plan`, `_structure_run`;
//! `syntheses/edit.py` `with_topics`): replaces the `topics` field of a synthesis.
//!
//! The decisions come first, in Python's order: the target, the topics (known, none covered by another synthesis),
//! the new text, whether the file can be written; every refusal of Python's is answered with exit code 2 and its
//! words. A synthesis Python loads with an error this port cannot tell for certain, a carriage return, a topic with
//! a control character or a curation log Python cannot append to go to Python before any write. The writes follow
//! as Python makes them: the log line holding the file as it was, then the file (the log is put back when the file
//! cannot be written), then the usage line. Python takes no write lock and touches no index for this command.

use super::covered::{broken_reason, covered_by};
use super::part::{log_is_usable, split_ref};
use super::plan::is_handle;
use super::section::bumped;
use crate::config::Env;
use crate::files;
use crate::frontmatter;
use crate::memories::{Outcome, done, log_text_before, writable_store};
use crate::notes::topics::{Topics, TopicsError};
use crate::platform::{files as platform_files, safe_io};
use crate::py;
use crate::usage::{self, Json};
use crate::yaml::{Layout, Value, dump};
use std::path::Path;

const FOLDER: &str = "syntheses";
const CURATION_LOG: &str = ".curation-log";

/// What the call asks.
pub struct TopicsRequest<'a> {
    pub env: &'a Env,
    pub store: Option<&'a Path>,
    /// The working folder, for the usage line; `None` when it cannot be read.
    pub cwd: Option<&'a Path>,
    /// `s:HANDLE`, as given.
    pub target: &'a str,
    /// The comma-separated ids, as given.
    pub topics: &'a str,
    pub today: &'a str,
}

fn refused(message: &str) -> Outcome {
    done(String::new(), format!("mem: {message}\n"), 2)
}

/// `_structure_topic_ids`: the ids without blanks and repeats, each one known.
fn checked(call: &TopicsRequest, root: &Path) -> Result<Vec<String>, Outcome> {
    let mut listed: Vec<String> = Vec::new();
    for id in call
        .topics
        .split(',')
        .map(py::strip)
        .filter(|t| !t.is_empty())
    {
        if !listed.iter().any(|seen| seen == id) {
            listed.push(id.to_owned());
        }
    }
    let known = match Topics::load(root) {
        Ok(known) => known,
        Err(TopicsError::Message(message)) => return Err(refused(&message)),
        Err(TopicsError::Unsupported) => {
            return Err(Outcome::unported("topics Python words itself"));
        }
    };
    if listed.is_empty() {
        return Err(refused("at least one topic is required"));
    }
    if let Some(unknown) = listed.iter().find(|id| !known.contains(id)) {
        return Err(refused(&format!(
            "unknown topic '{unknown}': use an id from topics.yaml or add it there"
        )));
    }
    Ok(listed)
}

/// `_structure_topic_clash`: another synthesis that covers one of the ids.
fn clash(root: &Path, handle: &str, listed: &[String]) -> Result<(), Outcome> {
    let Ok(covered) = covered_by(&root.join(FOLDER)) else {
        return Err(Outcome::unported("a synthesis Python reads differently"));
    };
    for other in covered.iter().filter(|other| other.handle != handle) {
        if let Some(id) = listed.iter().find(|id| other.topics.contains(id)) {
            return Err(refused(&format!(
                "s:{} already covers the topic {id}",
                other.handle
            )));
        }
    }
    Ok(())
}

/// `_topics_range`: the first line that starts the field and the ones that continue it.
fn field_range(lines: &[&str]) -> Option<(usize, usize)> {
    let start = lines.iter().position(|line| line.starts_with("topics:"))?;
    let continues =
        |line: &str| line.starts_with("- ") || line.chars().next().is_some_and(py::is_space);
    let end = lines[start + 1..]
        .iter()
        .position(|line| !continues(line))
        .map_or(lines.len(), |at| start + 1 + at);
    Some((start, end))
}

/// `with_topics`: the new text of the file, or the answer when Python refuses or this port cannot tell.
fn rewritten((name, old): (&str, &str), listed: &[String], today: &str) -> Result<String, Outcome> {
    match broken_reason(old) {
        Ok(None) => {}
        Ok(Some(reason)) => return Err(refused(&format!("{name}: ValueError: {reason}"))),
        Err(_) => return Err(Outcome::unported("a synthesis Python reads differently")),
    }
    let Some(parts) = frontmatter::split(old) else {
        return Err(Outcome::unported("a synthesis Python reads differently"));
    };
    let head = parts.head();
    let mut lines: Vec<&str> = head.split('\n').collect();
    lines.pop();
    let Some((start, end)) = field_range(&lines) else {
        return Err(refused(&format!("{name} has no topics field")));
    };
    // Python dumps a control character escaped; this emitter's escapes are not proven the same
    if listed.iter().any(|id| id.chars().any(char::is_control)) {
        return Err(Outcome::unported("a control character in a topic"));
    }
    let value = Value::List(listed.iter().cloned().map(Value::Str).collect());
    let Ok(dumped) = dump(&value, Layout::Flow) else {
        return Err(Outcome::unported("a value the emitter refuses"));
    };
    let field = format!("topics: {}", dumped.split('\n').next().unwrap_or(""));
    lines.splice(start..end, [field.as_str()]);
    let new = bumped(
        &frontmatter::join(&(lines.join("\n") + "\n"), parts.body, Some(&parts)),
        today,
    );
    // `_check_topics`: the new field reads back as the ids
    let reads_back = frontmatter::split(&new)
        .and_then(|parts| crate::yaml::load(&parts.head(), crate::yaml::Profile::Safe).ok())
        .and_then(|meta| match super::super::meta::get(&meta, "topics") {
            Some(Value::List(got)) => Some(got.clone()),
            _ => None,
        })
        .is_some_and(|got| {
            got.len() == listed.len()
                && got
                    .iter()
                    .zip(listed)
                    .all(|(got, id)| matches!(got, Value::Str(text) if text == id))
        });
    if reads_back {
        Ok(new)
    } else {
        Err(Outcome::unported("a topics field Python words itself"))
    }
}

/// `_synthesis_require_writable`: the file and its folder must be writable.
fn writable(path: &Path, name: &str) -> Result<(), Outcome> {
    if platform_files::can_write(path) && path.parent().is_some_and(platform_files::can_write) {
        Ok(())
    } else {
        Err(refused(&format!("not writable: {name}")))
    }
}

/// `_write_logged_changes`: the log line, then the file; the log is put back when the file cannot be written.
fn write(path: &Path, (old, new): (&str, &str), now: &str, handle: &str) -> Result<(), Outcome> {
    let log = path.with_file_name(CURATION_LOG);
    let kept = std::fs::read(&log).ok();
    log_text_before(path, (handle, "topics"), old, now)
        .map_err(|error| refused(&files::io_error(&log, &error).message))?;
    match std::fs::read(path) {
        Ok(now_bytes) if now_bytes == old.as_bytes() => {}
        _ => {
            restore(&log, kept.as_deref());
            // `_logged_changes_unchanged`'s ValueError, after which Python puts the log back as here
            let name = path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            return Err(refused(&format!(
                "{name} changed since it was read, so nothing was written: run the command again"
            )));
        }
    }
    safe_io::replace_file(path, new.as_bytes(), None).map_err(|error| {
        restore(&log, kept.as_deref());
        refused(&files::io_error(path, &error).message)
    })
}

fn restore(log: &Path, kept: Option<&[u8]>) {
    match kept {
        Some(bytes) => {
            let _ = safe_io::replace_file(log, bytes, None);
        }
        None => {
            let _ = std::fs::remove_file(log);
        }
    }
}

/// Runs `mem synthesis topics`: the answer, or `Defer` before anything was written.
#[must_use]
pub fn replace_topics(call: &TopicsRequest) -> Outcome {
    let root = match writable_store(call.store) {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let (handle, section) = split_ref(call.target);
    let path = root.join(FOLDER).join(format!("{handle}.md"));
    if !is_handle(handle) || !files::is_file(&path) {
        return refused(&format!("no synthesis named {}", call.target));
    }
    if section.is_some() {
        return refused("topics takes s:<handle>");
    }
    let listed = match checked(call, root) {
        Ok(listed) => listed,
        Err(outcome) => return outcome,
    };
    if let Err(outcome) = clash(root, handle, &listed) {
        return outcome;
    }
    let Some(old) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    else {
        return Outcome::unported("a synthesis that cannot be read");
    };
    let name = format!("{handle}.md");
    let new = match rewritten((&name, &old), &listed, call.today) {
        Ok(new) => new,
        Err(outcome) => return outcome,
    };
    if !log_is_usable(&path.with_file_name(CURATION_LOG)) {
        return Outcome::unported("a curation log Python cannot append to");
    }
    if let Err(outcome) = writable(&path, &name) {
        return outcome;
    }
    let now = usage::utc_stamp(call.env);
    if let Err(outcome) = write(&path, (&old, &new), &now, handle) {
        return outcome;
    }
    usage::log_usage(
        Some(root),
        &[
            ("cmd", Json::Str("synthesis".to_owned())),
            ("action", Json::Str("topics".to_owned())),
        ],
        call.env,
        &now,
        call.cwd,
    );
    done(
        format!("s:{handle}\ttopics {}\n", listed.join(", ")),
        String::new(),
        0,
    )
}

#[cfg(test)]
mod tests;
