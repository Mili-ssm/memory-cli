//! The check of a compaction summary behind `mem compact-log` and `mem hook post-compact`
//! (`session/compact_log.py`): the handoff mismatch lines to print, and one hook log line of counts and flags.

use super::handoff::{self, Undecided};
use crate::config::Env;
use crate::usage::{Json, hook_log};
use serde_json::{Map, Value};
use std::path::Path;
use std::time::Instant;

const PARSE_LIMIT: usize = 1_000_000;
const OUT_LIMIT: usize = 300;
const SESSION_LIMIT: usize = 64;

fn is_session_id(text: &str) -> bool {
    (1..=SESSION_LIMIT).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// `_entry`: the hook log line of a compaction, counts and flags only.
fn entry(
    data: &Map<String, Value>,
    summary: &str,
    found: &handoff::Found,
    lines: usize,
    items: usize,
    started: Instant,
) -> Result<Vec<(&'static str, Json)>, Undecided> {
    let text: String = summary.chars().take(PARSE_LIMIT).collect();
    let text_of = |key: &str| data.get(key).and_then(Value::as_str);
    let count = |n: usize| Json::Int(i64::try_from(n).unwrap_or(i64::MAX));
    Ok(vec![
        ("hook", Json::Str("post-compact".to_owned())),
        (
            "trigger",
            text_of("trigger")
                .filter(|t| matches!(*t, "manual" | "auto"))
                .map_or(Json::Null, |t| Json::Str(t.to_owned())),
        ),
        (
            "session",
            text_of("session_id")
                .filter(|s| is_session_id(s))
                .map_or(Json::Null, |s| Json::Str(s.to_owned())),
        ),
        ("chars", count(summary.chars().count())),
        ("marker", Json::Bool(handoff::has_marker(&text))),
        (
            "handoff",
            Json::List(
                handoff::FIELDS
                    .iter()
                    .filter(|name| found.iter().any(|(known, _)| known == *name))
                    .map(|name| Json::Str((*name).to_owned()))
                    .collect(),
            ),
        ),
        (
            "plan_named",
            Json::Bool(handoff::names_plan(handoff::field(found, "plan"))?),
        ),
        ("unrecorded", count(items)),
        ("mismatches", count(lines)),
        (
            "ms",
            Json::Int(i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)),
        ),
    ])
}

fn nudge(items: usize) -> String {
    let noun = if items == 1 {
        "1 item".to_owned()
    } else {
        format!("{items} items")
    };
    format!(
        "The summary lists {noun} marked \"not yet recorded\": record each with mem remember before you continue."
    )
}

/// `check`: the text to print (empty for none) for the hook JSON `data`; with `log` it also appends the log line to the
/// data folder `env` locates. Empty without a `compact_summary` string, and then nothing is logged.
///
/// # Errors
/// [`Undecided`] before anything is written, when the summary needs a `\w` answer this port lacks.
pub fn check(
    data: &Map<String, Value>,
    env: &Env,
    cwd: &Path,
    started: Instant,
    log: bool,
) -> Result<String, Undecided> {
    let Some(summary) = data.get("compact_summary").and_then(Value::as_str) else {
        return Ok(String::new());
    };
    let text: String = summary.chars().take(PARSE_LIMIT).collect();
    let found = handoff::parse(&text);
    let lines = handoff::mismatches(&found, cwd)?;
    let items = handoff::unrecorded(&text)?;
    let mut out = Vec::new();
    if items > 0 {
        out.push(nudge(items));
    }
    out.extend(lines.iter().cloned());
    if log {
        hook_log::append(
            env,
            &entry(data, summary, &found, lines.len(), items, started)?,
        );
    }
    Ok(out.join("\n").chars().take(OUT_LIMIT).collect())
}

#[cfg(test)]
mod tests;
