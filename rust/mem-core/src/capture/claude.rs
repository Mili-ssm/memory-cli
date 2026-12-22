//! The events of one Claude Code transcript entry (`_events` and its helpers in `capture/extract.py`). Who is the
//! owner is decided by `origin.kind`, not by the entry type: most string user entries are subagent reports.

use super::event_lines::{
    AGENT_LIMIT, HUMAN_LIMIT, REPORT_LIMIT, flat, result_event, text_of, tool_arg, tool_use_line,
};
use super::value::{blocks, is_none, is_text, text, truthy};
use super::{LineError, Tools};
use crate::py::json::value::PyValue;
use crate::py::{is_space, strip};

fn is_human(origin: Option<&PyValue>) -> bool {
    origin.is_some_and(|o| matches!(o, PyValue::Dict(_)) && is_text(o.get("kind"), "human"))
}

/// The attachment of a queued prompt that is not meta.
fn queued_prompt(entry: &PyValue) -> Option<&PyValue> {
    let attachment = entry.get("attachment")?;
    let queued = matches!(attachment, PyValue::Dict(_))
        && is_text(attachment.get("type"), "queued_command")
        && is_text(attachment.get("commandMode"), "prompt")
        && !truthy(attachment.get("isMeta"))
        && !truthy(entry.get("isMeta"));
    queued.then_some(attachment)
}

fn attachment_events(entry: &PyValue) -> Vec<String> {
    let Some(attachment) = queued_prompt(entry) else {
        return Vec::new();
    };
    // the origin of a queued command sits on the attachment; a key present there (even null) wins
    let origin = match attachment.get("origin") {
        Some(own) => Some(own),
        None => entry.get("origin"),
    };
    let human = is_none(origin) || is_human(origin);
    let limit = if human { HUMAN_LIMIT } else { REPORT_LIMIT };
    let body = flat(&text_of(attachment.get("prompt")), limit);
    match (body.is_empty(), human) {
        (true, _) => Vec::new(),
        (false, true) => vec![format!("OWNER: {body}")],
        (false, false) => vec![format!("REPORT: {body}")],
    }
}

fn assistant_events(content: Option<&PyValue>, tools: &mut Tools) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(plain) = content.and_then(text) {
        let body = flat(&plain, AGENT_LIMIT);
        if !body.is_empty() {
            out.push(format!("AGENT: {body}"));
        }
        return out;
    }
    for block in blocks(content) {
        let body = block.get("text").and_then(text);
        if is_text(block.get("type"), "text") && body.is_some() {
            let body = flat(&body.unwrap_or_default(), AGENT_LIMIT);
            if !body.is_empty() {
                out.push(format!("AGENT: {body}"));
            }
        } else if is_text(block.get("type"), "tool_use") {
            let argument = tool_arg(block.get("input"));
            out.push(tool_use_line(
                block.get("name"),
                block.get("id"),
                &argument,
                tools,
            ));
        }
    }
    out
}

/// `names.get(tool_use_id, "?")`: a list or a dict as key raises `TypeError` in Python.
pub(super) fn name_for(id: Option<&PyValue>, tools: &Tools) -> Result<String, LineError> {
    match id {
        Some(PyValue::List(_) | PyValue::Dict(_)) => Err(LineError),
        Some(value) => Ok(text(value)
            .and_then(|key| tools.names.get(key.as_ref()).cloned())
            .unwrap_or_else(|| "?".to_owned())),
        None => Ok("?".to_owned()),
    }
}

fn result_events(content: Option<&PyValue>, tools: &mut Tools) -> Result<Vec<String>, LineError> {
    let mut out = Vec::new();
    for block in blocks(content) {
        if !is_text(block.get("type"), "tool_result") {
            continue;
        }
        let name = name_for(block.get("tool_use_id"), tools)?;
        let failed = truthy(block.get("is_error"));
        if let Some(event) = result_event(failed, || text_of(block.get("content")), &name, tools) {
            out.push(event);
        }
    }
    Ok(out)
}

fn user_text_events(entry: &PyValue, content: Option<&PyValue>) -> Vec<String> {
    if truthy(entry.get("isMeta")) || truthy(entry.get("isCompactSummary")) {
        return Vec::new();
    }
    let body_text = text_of(content);
    if strip(&body_text).is_empty() {
        return Vec::new();
    }
    let origin = entry.get("origin");
    let human = is_human(origin)
        || (is_none(origin) && !body_text.trim_start_matches(is_space).starts_with('<'));
    let body = flat(&body_text, if human { HUMAN_LIMIT } else { REPORT_LIMIT });
    if body.is_empty() {
        Vec::new()
    } else if human {
        vec![format!("OWNER: {body}")]
    } else if !is_none(origin) {
        vec![format!("REPORT: {body}")]
    } else {
        Vec::new()
    }
}

/// `_events`: the extract lines (without the line number prefix) of one transcript entry.
///
/// # Errors
/// [`LineError`] where Python raises (a list or dict as `tool_use_id`).
pub fn events(entry: &PyValue, tools: &mut Tools) -> Result<Vec<String>, LineError> {
    let kind = entry.get("type").and_then(text);
    if kind.as_deref() == Some("attachment") {
        return Ok(attachment_events(entry));
    }
    let message = entry.get("message");
    let content = message.and_then(|m| m.get("content"));
    match kind.as_deref() {
        Some("assistant") => Ok(assistant_events(content, tools)),
        Some("user") => {
            let mut out = result_events(content, tools)?;
            out.extend(user_text_events(entry, content));
            Ok(out)
        }
        _ => Ok(Vec::new()),
    }
}
