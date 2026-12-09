//! The facts of one stream-json session (`headless.py` `parse` and its helpers): writes with their exit status,
//! denials, cost per model, the result.
//!
//! Python raises on a line whose JSON is not an object, or a tool part without `id`/`name`; these are skipped
//! here (the `claude` CLI never writes them).

use crate::py;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// `NO_COST`: the reason `cost_known` is false (the callers' stop-spending message).
pub const NO_COST: &str = "a session ended without a cost report";

/// What `parse` returns (Python's dict, same keys).
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub writes: u32,
    pub write_errors: u32,
    pub denied: u32,
    pub tool_errors: u32,
    pub model_usage: Value,
    pub cost: f64,
    pub cost_known: bool,
    pub error: bool,
    pub answer: String,
    pub has_result: bool,
}

type Uses = HashMap<String, (String, String)>;

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_none_or(|n| n != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

fn content(event: &Map<String, Value>) -> Option<&Vec<Value>> {
    event
        .get("message")?
        .as_object()?
        .get("content")?
        .as_array()
}

fn tool_uses(parts: &[Value], uses: &mut Uses) {
    for part in parts.iter().filter_map(Value::as_object) {
        if part.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let (Some(id), Some(name)) = (
            part.get("id").and_then(Value::as_str),
            part.get("name").and_then(Value::as_str),
        ) else {
            continue;
        };
        let command = part
            .get("input")
            .and_then(Value::as_object)
            .and_then(|input| input.get("command"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        uses.insert(id.to_owned(), (name.to_owned(), command.to_owned()));
    }
}

fn result_text(body: Option<&Value>) -> String {
    match body {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|block| {
                block
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// `WRITE_COMMAND.match`: `\s*mem synthesis (new|add|edit|append)\b` at the start of `command`.
fn is_write_command(command: &str) -> bool {
    let rest = command.trim_start_matches(py::is_space);
    let Some(rest) = rest.strip_prefix("mem synthesis ") else {
        return false;
    };
    ["new", "add", "edit", "append"].iter().any(|verb| {
        rest.strip_prefix(verb).is_some_and(|after| {
            !after
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
    })
}

fn is_write(name: &str, command: &str) -> bool {
    name == "Write" || (name == "Bash" && is_write_command(command))
}

/// `DENIED.search(text)`, case-insensitive as Python's `re.IGNORECASE` folds (`ſ` is `s`, `ı` is `i`, K is `k`).
fn denied(text: &str) -> bool {
    let folded: Vec<char> = text
        .chars()
        .map(|c| match c {
            'ı' => 'i',
            'ſ' => 's',
            other => other.to_lowercase().next().unwrap_or(other),
        })
        .collect();
    let at = |start: usize, word: &str| {
        let end = start + word.chars().count();
        folded
            .get(start..end)
            .is_some_and(|slice| slice.iter().copied().eq(word.chars()))
    };
    let near = |first: &str, second: &str, start: usize| {
        let after = start + first.chars().count();
        (0..=40)
            .take_while(|gap| *gap == 0 || folded.get(after + gap - 1).is_some_and(|c| *c != '\n'))
            .any(|gap| at(after + gap, second))
    };
    (0..folded.len()).any(|i| {
        at(i, "requested permissions")
            || at(i, "haven't granted")
            || (at(i, "permission") && near("permission", "denied", i))
            || (at(i, "denied") && near("denied", "permission", i))
    })
}

fn tally_result(out: &mut Parsed, uses: &Uses, part: &Map<String, Value>) {
    let key = part
        .get("tool_use_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (name, command) = uses.get(key).cloned().unwrap_or_default();
    let text = result_text(part.get("content"));
    let failed = truthy(part.get("is_error"));
    if failed {
        out.tool_errors += 1;
        out.denied += u32::from(denied(&text));
    }
    if is_write(&name, &command) {
        out.writes += 1;
        out.write_errors += u32::from(failed);
    }
}

fn tally_final(out: &mut Parsed, event: &Map<String, Value>) {
    out.has_result = true;
    out.answer = match event.get("result") {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(), // a falsy result reads as "", Python keeps any other truthy value as it is
    };
    out.model_usage = match event.get("modelUsage") {
        Some(usage) if truthy(Some(usage)) => usage.clone(),
        _ => Value::Object(Map::new()),
    };
    let cost = match event.get("total_cost_usd") {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => py::float(text).unwrap_or(f64::NAN),
        _ => f64::NAN,
    };
    out.cost_known = cost.is_finite() && cost >= 0.0;
    out.cost = if out.cost_known { cost } else { 0.0 };
    out.error = truthy(event.get("is_error"));
}

/// `parse`: the facts of the stream-json `stdout`; a line that is not JSON is skipped.
#[must_use]
pub fn parse(stdout: &str) -> Parsed {
    let mut out = Parsed {
        writes: 0,
        write_errors: 0,
        denied: 0,
        tool_errors: 0,
        model_usage: Value::Object(Map::new()),
        cost: 0.0,
        cost_known: false,
        error: true,
        answer: String::new(),
        has_result: false,
    };
    let mut uses = Uses::new();
    let events = py::splitlines(stdout)
        .into_iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok());
    for event in events {
        let Some(event) = event.as_object() else {
            continue;
        };
        let parts = content(event);
        match (event.get("type").and_then(Value::as_str), parts) {
            (Some("assistant"), Some(parts)) => tool_uses(parts, &mut uses),
            (Some("user"), Some(parts)) => {
                for part in parts.iter().filter_map(Value::as_object) {
                    if part.get("type").and_then(Value::as_str) == Some("tool_result") {
                        tally_result(&mut out, &uses, part);
                    }
                }
            }
            (Some("result"), _) => tally_final(&mut out, event),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn line(value: &Value) -> String {
        format!("{value}\n")
    }

    fn assistant(id: &str, name: &str, command: &str) -> String {
        line(&json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": id, "name": name, "input": {"command": command}}]}}))
    }

    fn user(id: &str, error: bool, text: &str) -> String {
        line(&json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": error, "content": text}]}}))
    }

    #[test]
    fn no_result_event_is_an_error_without_cost() {
        let parsed = parse("not json\n[1]\n7\n");
        assert!(!parsed.has_result);
        assert!(parsed.error);
        assert!(!parsed.cost_known);
    }

    #[test]
    fn a_result_carries_answer_cost_and_usage() {
        let stdout = line(
            &json!({"type": "result", "result": "done", "total_cost_usd": 0.25,
            "modelUsage": {"m": {"costUSD": 0.25}}, "is_error": false}),
        );
        let parsed = parse(&stdout);
        assert!(parsed.has_result && !parsed.error && parsed.cost_known);
        assert_eq!((parsed.answer.as_str(), parsed.cost), ("done", 0.25));
        assert_eq!(parsed.model_usage, json!({"m": {"costUSD": 0.25}}));
    }

    #[test]
    fn a_bad_cost_is_unknown_and_zero() {
        for cost in [json!(null), json!(-1), json!(true), json!("x"), json!([1])] {
            let parsed = parse(&line(&json!({"type": "result", "total_cost_usd": cost})));
            assert!(!parsed.cost_known && parsed.cost == 0.0, "{cost}");
        }
        let parsed = parse(&line(
            &json!({"type": "result", "total_cost_usd": " 1_5.5 "}),
        ));
        assert_eq!((parsed.cost_known, parsed.cost), (true, 15.5));
    }

    #[test]
    fn writes_errors_and_denials_are_tallied() {
        let stdout = [
            assistant("a", "Write", ""),
            assistant("b", "Bash", " mem synthesis edit foo"),
            assistant("c", "Bash", "mem synthesis newer"),
            assistant("d", "Bash", "ls"),
            user("a", false, "ok"),
            user(
                "b",
                true,
                "The tool requested Permissions you haven't granted",
            ),
            user("c", false, "x"),
            user("d", true, "Permission to use it was DENIED"),
            user("zz", true, "orphan"),
        ]
        .concat();
        let parsed = parse(&stdout);
        assert_eq!(
            (
                parsed.writes,
                parsed.write_errors,
                parsed.tool_errors,
                parsed.denied
            ),
            (2, 1, 3, 2)
        );
    }

    #[test]
    fn the_denial_pattern_follows_the_regex() {
        for yes in [
            "denied: no permission",
            "permission was denied",
            "HAVEN'T GRANTED",
            "ReQuested Permissions",
        ] {
            assert!(denied(yes), "{yes}");
        }
        let far = format!("permission{}denied", "x".repeat(41));
        for no in ["permission\ndenied", "requested permission", far.as_str()] {
            assert!(!denied(no), "{no}");
        }
        assert!(denied(&format!("permission{}denied", "x".repeat(40))));
    }

    #[test]
    fn block_results_join_their_text_with_spaces() {
        let stdout = [
            assistant("a", "Write", ""),
            line(&json!({"type": "user", "message": {"content": [{"type": "tool_result",
                "tool_use_id": "a", "is_error": 1, "content": [{"text": "permission"}, {"text": "denied"}]}]}})),
        ]
        .concat();
        assert_eq!(parse(&stdout).denied, 1);
    }

    #[test]
    fn a_line_split_by_python_boundaries_is_not_json() {
        let stdout =
            line(&json!({"type": "result", "result": "a\u{2028}b"})).replace("\\u2028", "\u{2028}");
        assert!(!parse(&stdout).has_result);
    }
}
