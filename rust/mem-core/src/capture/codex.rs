//! A Codex rollout (`~/.codex/sessions/.../rollout-*.jsonl`) as extract event lines (`capture/codex_rollout.py`).
//!
//! The owner's words come only from `response_item` messages of role `user` (the `event_msg` copies are
//! duplicates); injected context and developer messages are not the owner's.

use super::digits::is_digit;
use super::event_lines::{AGENT_LIMIT, HUMAN_LIMIT, flat, result_event, tool_arg, tool_use_line};
use super::value::{is_dict, is_text, text};
use super::{LineError, Tools, claude::name_for};
use crate::py::json::syntax::TOO_DEEP;
use crate::py::json::value::{Beyond, PyValue, parse_value_state};
use crate::py::{is_space, strip};

const SUBAGENT_ARGS: [&str; 3] = ["message", "cmd", "target"];
const FAILED_PREFIX: &str = "Script failed";
const OUTPUT_MARK: &str = "Output:\n";
const PROCESS_EXIT: &str = "Process exited with code ";
const EXEC_MIN_PARTS: usize = 2;
/// Outer types that carry no content for the extract; any other outer type is counted as skipped.
const KNOWN_OUTER: [&str; 8] = [
    "session_meta",
    "turn_context",
    "event_msg",
    "response_item",
    "compacted",
    "token_usage_record",
    "world_state",
    "inter_agent_communication_metadata",
];
const CALLS: [&str; 2] = ["custom_tool_call", "function_call"];
const OUTPUTS: [&str; 2] = ["custom_tool_call_output", "function_call_output"];
/// The substrings that make a line before the window worth decoding (`prime_marks`).
pub const PRIME_MARKS: [&str; 2] = ["_call", "session_meta"];

/// Whether the first line of a file is a Codex `session_meta` item (a first line nested too deeply is none).
#[must_use]
pub fn is_rollout(first_line: &str) -> bool {
    matches!(parse_value_state(first_line), Ok(Some(entry)) if is_dict(&entry) && is_text(entry.get("type"), "session_meta"))
}

/// `_INJECTED.fullmatch(text)` for the known injected envelopes; `text` is already stripped. Arbitrary XML-like
/// text can be the owner's, so only these are filtered.
fn is_injected(text: &str) -> bool {
    agents_envelope(text) || tagged_envelope(text)
}

/// `# AGENTS.md instructions[ for /<path>]` line, then `<INSTRUCTIONS>...</INSTRUCTIONS>`.
fn agents_envelope(text: &str) -> bool {
    const FOR: &str = " for /";
    let Some(rest) = text.strip_prefix("# AGENTS.md instructions") else {
        return false;
    };
    let Some(newline) = rest.find('\n') else {
        return false;
    };
    let line = &rest[..newline];
    let header = line.chars().all(|c| c == ' ' || c == '\t')
        || (line.starts_with(FOR) && line.len() > FOR.len());
    let body = rest[newline + 1..].trim_start_matches(is_space);
    header
        && body
            .strip_prefix("<INSTRUCTIONS>")
            .is_some_and(|inner| inner.ends_with("</INSTRUCTIONS>"))
}

/// `<name[ attributes]>...</name>` for the known names.
fn tagged_envelope(text: &str) -> bool {
    const EXTERNAL: &str = "external_codex_apps_";
    let Some(rest) = text.strip_prefix('<') else {
        return false;
    };
    let run = rest
        .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
        .unwrap_or(rest.len());
    let name = &rest[..run];
    let known = matches!(
        name,
        "environment_context" | "codex_internal_context" | "send_user_message_question_reply"
    ) || (name.starts_with(EXTERNAL) && name.len() > EXTERNAL.len());
    let after = &rest[run..];
    let opened = if let Some(inner) = after.strip_prefix('>') {
        Some(inner)
    } else if after.starts_with(is_space) {
        after.find('>').map(|at| &after[at + 1..])
    } else {
        None
    };
    known && opened.is_some_and(|inner| inner.ends_with(&format!("</{name}>")))
}

/// `_texts`: the `text` strings of the dict blocks of a list (any block type).
fn texts(content: Option<&PyValue>) -> Vec<String> {
    let Some(PyValue::List(items)) = content else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|b| is_dict(b))
        .filter_map(|b| {
            b.get("text")
                .and_then(text)
                .map(std::borrow::Cow::into_owned)
        })
        .collect()
}

fn message_events(payload: &PyValue) -> Vec<String> {
    let role = payload.get("role").and_then(text);
    let (label, limit, kept) = match role.as_deref() {
        Some("user") => (
            "OWNER",
            HUMAN_LIMIT,
            texts(payload.get("content"))
                .into_iter()
                .filter(|t| !is_injected(strip(t)))
                .collect::<Vec<_>>(),
        ),
        Some("assistant") => ("AGENT", AGENT_LIMIT, texts(payload.get("content"))),
        _ => return Vec::new(),
    };
    let body = flat(&kept.join(" "), limit);
    if body.is_empty() {
        Vec::new()
    } else {
        vec![format!("{label}: {body}")]
    }
}

/// `json.loads(text)` where Python catches `ValueError` (and not `RecursionError`): `Ok(None)` for a value error.
fn loads_catching_value_error(text: &str) -> Result<Option<PyValue>, LineError> {
    match parse_value_state(text) {
        Ok(value) => Ok(value),
        Err(Beyond(TOO_DEEP)) => Err(LineError),
        Err(Beyond(_)) => Ok(None),
    }
}

fn subagent_arg(args: &PyValue) -> String {
    SUBAGENT_ARGS
        .iter()
        .filter_map(|key| args.get(key).and_then(text))
        .find(|v| !v.is_empty())
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_default()
}

fn argument(payload: &PyValue) -> Result<String, LineError> {
    if is_text(payload.get("type"), "custom_tool_call")
        && let Some(raw) = payload.get("input").and_then(text)
    {
        return Ok(raw.into_owned());
    }
    // `json.loads(arguments or "")`: a falsy or non-string value is a `ValueError` or `TypeError`, caught
    let Some(raw) = payload.get("arguments").and_then(text) else {
        return Ok(String::new());
    };
    let Some(args) = loads_catching_value_error(&raw)? else {
        return Ok(String::new());
    };
    let first = tool_arg(Some(&args));
    Ok(if first.is_empty() {
        subagent_arg(&args)
    } else {
        first
    })
}

fn call_events(payload: &PyValue, tools: &mut Tools) -> Result<Vec<String>, LineError> {
    let argument = argument(payload)?;
    Ok(vec![tool_use_line(
        payload.get("name"),
        payload.get("call_id"),
        &argument,
        tools,
    )])
}

/// `_output_text`: a string, the `output` or `content` of a dict (recursively), or the texts of a list.
fn output_text(output: Option<&PyValue>) -> String {
    match output {
        Some(dict @ PyValue::Dict(_)) => {
            // `get("output", get("content"))`: a present `output` wins even when null
            let inner = if dict.get("output").is_some() {
                dict.get("output")
            } else {
                dict.get("content")
            };
            output_text(inner)
        }
        Some(value) => text(value).map_or_else(
            || texts(Some(value)).join(" "),
            std::borrow::Cow::into_owned,
        ),
        None => String::new(),
    }
}

/// The shell runner's metadata part, separate from the command's own output.
fn exec_result(output: Option<&PyValue>) -> Option<PyValue> {
    let parts = texts(output);
    if parts.len() < EXEC_MIN_PARTS || !parts[0].starts_with("Script completed\nWall time ") {
        return None;
    }
    let meta = parse_value_state(&parts[1]).ok().flatten()?;
    ["chunk_id", "wall_time_seconds", "exit_code", "output"]
        .iter()
        .all(|key| meta.get(key).is_some())
        .then_some(meta)
}

/// `^Process exited with code (-?\d+)(?:\r?\n|$)`: whether the number has a digit other than ASCII 0 (Python's
/// `strip("0")` leaves the zero of another script, which then counts as a failure).
fn process_exit_failed(text: &str) -> bool {
    let Some(rest) = text.strip_prefix(PROCESS_EXIT) else {
        return false;
    };
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let digits = rest.find(|c: char| !is_digit(c)).unwrap_or(rest.len());
    let tail = &rest[digits..];
    let ends = tail.is_empty() || tail.starts_with('\n') || tail.starts_with("\r\n");
    digits > 0 && ends && rest[..digits].chars().any(|c| c != '0')
}

fn is_nonzero_int(value: Option<&PyValue>) -> bool {
    match value {
        Some(PyValue::Int(n)) => *n != 0,
        Some(PyValue::Big(_)) => true,
        _ => false,
    }
}

fn is_true(value: Option<&PyValue>) -> bool {
    matches!(value, Some(PyValue::Bool(true)))
}

fn output_events(payload: &PyValue, tools: &mut Tools) -> Result<Vec<String>, LineError> {
    let name = name_for(payload.get("call_id"), tools)?;
    let raw = payload.get("output");
    let meta = if name == "exec" {
        exec_result(raw)
    } else {
        None
    };
    let output = meta.as_ref().or(raw);
    let body = output_text(output);
    let exit_code = match output {
        Some(dict @ PyValue::Dict(_)) => dict.get("exit_code"),
        _ => payload.get("exit_code"),
    };
    let failed = is_nonzero_int(exit_code)
        || is_true(payload.get("is_error"))
        || output.is_some_and(|o| is_dict(o) && is_true(o.get("is_error")))
        || body.starts_with(FAILED_PREFIX)
        || process_exit_failed(&body);
    let shown = if failed {
        match body.split_once(OUTPUT_MARK) {
            Some((_, after)) if !after.is_empty() => after.to_owned(),
            _ => body,
        }
    } else {
        body
    };
    Ok(result_event(failed, || shown, &name, tools)
        .into_iter()
        .collect())
}

fn item_events(payload: &PyValue, tools: &mut Tools) -> Result<Vec<String>, LineError> {
    let kind = payload.get("type").and_then(text);
    let kind = kind.as_deref();
    if kind == Some("message") {
        return Ok(message_events(payload));
    }
    if kind.is_some_and(|k| CALLS.contains(&k)) {
        return call_events(payload, tools);
    }
    if kind.is_some_and(|k| OUTPUTS.contains(&k)) {
        return output_events(payload, tools);
    }
    Ok(Vec::new())
}

/// `events`: the extract lines (without the line number prefix) of one rollout item.
///
/// # Errors
/// [`LineError`] for an unknown outer type and where Python raises.
pub fn events(entry: &PyValue, tools: &mut Tools) -> Result<Vec<String>, LineError> {
    let kind = entry.get("type").and_then(text);
    if !kind.as_deref().is_some_and(|k| KNOWN_OUTER.contains(&k)) {
        return Err(LineError);
    }
    let Some(payload) = entry.get("payload").filter(|p| is_dict(p)) else {
        return Ok(Vec::new());
    };
    if kind.as_deref() == Some("session_meta") {
        tools.subagent = payload
            .get("thread_source")
            .is_some_and(|v| !is_text(Some(v), "user"));
    }
    if kind.as_deref() != Some("response_item") || tools.subagent {
        return Ok(Vec::new());
    }
    item_events(payload, tools)
}
